//! Execution-only Dev Container environment. Templates are persisted, secrets
//! are resolved only by the authorized helper, never during discovery/import.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    /// Unresolved identity declaration; resolved only during authorized execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_user: Option<String>,
    #[serde(default)]
    pub remote_env: BTreeMap<String, Option<String>>,
    #[serde(default = "default_probe")]
    pub user_env_probe: String,
}
impl Default for Environment {
    fn default() -> Self {
        Self {
            execution_user: None,
            remote_env: BTreeMap::new(),
            user_env_probe: default_probe(),
        }
    }
}
fn default_probe() -> String {
    "loginInteractiveShell".into()
}
impl Environment {
    pub fn from_layers(layers: &[serde_json::Value]) -> Result<(Self, Option<String>), String> {
        let mut result = Self {
            user_env_probe: default_probe(),
            ..Self::default()
        };
        let mut container_user = None;
        let mut remote_user = None;
        for layer in layers {
            for (key, slot) in [
                ("containerUser", &mut container_user),
                ("remoteUser", &mut remote_user),
            ] {
                if let Some(value) = layer.get(key) {
                    *slot = Some(
                        value
                            .as_str()
                            .ok_or("Dev Container user must be a string")?
                            .to_string(),
                    );
                }
            }
            if let Some(value) = layer.get("userEnvProbe") {
                result.user_env_probe = value
                    .as_str()
                    .ok_or("Invalid Dev Container userEnvProbe")?
                    .into();
            }
            if let Some(value) = layer.get("remoteEnv") {
                for (key, value) in value.as_object().ok_or("Invalid Dev Container remoteEnv")? {
                    result.remote_env.insert(
                        key.clone(),
                        if value.is_null() {
                            None
                        } else {
                            Some(
                                value
                                    .as_str()
                                    .ok_or(
                                        "Dev Container remoteEnv values must be strings or null",
                                    )?
                                    .into(),
                            )
                        },
                    );
                }
            }
        }
        let selected_user = remote_user.or(container_user);
        result.execution_user = selected_user.clone();
        result.validate()?;
        Ok((result, selected_user))
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.execution_user.as_ref().is_some_and(|value| {
            value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control)
        }) {
            return Err("Invalid Dev Container execution user declaration".into());
        }
        if !matches!(
            self.user_env_probe.as_str(),
            "none" | "interactiveShell" | "loginShell" | "loginInteractiveShell"
        ) {
            return Err("Invalid Dev Container userEnvProbe".into());
        }
        if self.remote_env.len() > 512
            || serde_json::to_vec(self)
                .map_err(|_| "Invalid Dev Container environment")?
                .len()
                > 32768
        {
            return Err("Dev Container remote environment exceeds bounds".into());
        }
        for (name, value) in &self.remote_env {
            if name.is_empty()
                || name.contains(['=', '\0'])
                || value.as_ref().is_some_and(|v| v.contains('\0'))
            {
                return Err("Invalid Dev Container environment entry".into());
            }
        }
        Ok(())
    }
    pub fn resolve_user(
        &self,
        target: &super::remote::ContainerExecTarget,
        container: &BTreeMap<String, String>,
        local: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<String>, String> {
        self.validate()?;
        let user = self
            .execution_user
            .as_ref()
            .map(|value| substitute(value, target, container, &local))
            .transpose()?;
        if let Some(user) = &user {
            let mut checked = target.clone();
            checked.user = Some(user.clone());
            checked.validate()?;
        }
        Ok(user)
    }
    pub fn resolve(
        &self,
        target: &super::remote::ContainerExecTarget,
        container: &BTreeMap<String, String>,
        local: impl Fn(&str) -> Option<String>,
    ) -> Result<BTreeMap<String, Option<String>>, String> {
        self.validate()?;
        self.remote_env
            .iter()
            .map(|(key, value)| {
                Ok((
                    key.clone(),
                    value
                        .as_ref()
                        .map(|value| substitute(value, target, container, &local))
                        .transpose()?,
                ))
            })
            .collect()
    }
}
fn substitute(
    value: &str,
    target: &super::remote::ContainerExecTarget,
    container: &BTreeMap<String, String>,
    local: &impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut rest = value;
    let mut out = String::new();
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        rest = &rest[at + 2..];
        let end = rest
            .find('}')
            .ok_or("Unterminated Dev Container environment substitution")?;
        let token = &rest[..end];
        let mut parts = token.splitn(3, ':');
        let kind = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let default = parts.next().unwrap_or_default();
        let replacement = match kind {
            "localEnv" => local(name).unwrap_or_else(|| default.into()),
            "containerEnv" => container
                .get(name)
                .cloned()
                .unwrap_or_else(|| default.into()),
            "localWorkspaceFolder" => target.workspace_local.to_string_lossy().into_owned(),
            "localWorkspaceFolderBasename" => target
                .workspace_local
                .file_name()
                .ok_or("Workspace has no basename")?
                .to_string_lossy()
                .into_owned(),
            "containerWorkspaceFolder" => target.workspace_root.clone(),
            "containerWorkspaceFolderBasename" => target
                .workspace_root
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .into(),
            _ => {
                return Err(
                    "Unsupported Dev Container environment substitution; resolve it explicitly"
                        .into(),
                )
            }
        };
        out.push_str(&replacement);
        if out.len() > 65536 {
            return Err("Resolved Dev Container environment exceeds bounds".into());
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    if out.contains('\0') || out.len() > 65536 {
        return Err("Invalid resolved Dev Container environment".into());
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_container_user_are_execution_settings_without_provisioning() {
        let (environment,user) = Environment::from_layers(&[
            serde_json::json!({"containerUser":"1000", "remoteEnv":{"PATH":"${containerEnv:PATH}:/image"}}),
            serde_json::json!({"containerUser":"developer", "remoteEnv":{"PATH":"${containerEnv:PATH}:/project"}}),
        ]).unwrap();
        assert_eq!(user.as_deref(), Some("developer"));
        assert_eq!(environment.user_env_probe, "loginInteractiveShell");
        assert_eq!(
            environment.remote_env["PATH"].as_deref(),
            Some("${containerEnv:PATH}:/project")
        );
        assert_eq!(
            serde_json::from_str::<Environment>("{}").unwrap(),
            Environment::default()
        );
        for mode in [
            "none",
            "interactiveShell",
            "loginShell",
            "loginInteractiveShell",
        ] {
            assert!(Environment::from_layers(&[serde_json::json!({"userEnvProbe":mode})]).is_ok());
        }
        assert!(
            Environment::from_layers(&[serde_json::json!({"remoteEnv":{"BAD=NAME":"value"}})])
                .is_err()
        );
        assert!(Environment::from_layers(&[serde_json::json!({"remoteEnv":{"VALUE":1}})]).is_err());
    }
    #[test]
    fn metadata_merge_keeps_remote_user_precedence_and_null_deletions() {
        let (env,user)=Environment::from_layers(&[serde_json::json!({"remoteUser":"image","remoteEnv":{"A":"image","B":"keep"}}),serde_json::json!({"containerUser":"root","remoteEnv":{"A":null},"userEnvProbe":"none"})]).unwrap();
        assert_eq!(user.as_deref(), Some("image"));
        assert_eq!(env.remote_env["A"], None);
        assert_eq!(env.remote_env["B"].as_deref(), Some("keep"));
        assert_eq!(env.user_env_probe, "none");
        assert!(Environment::from_layers(&[
            serde_json::json!({"userEnvProbe":"arbitrary command"})
        ])
        .is_err());
    }
}
