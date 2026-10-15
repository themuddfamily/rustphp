//! Pure browser launch and URL planning, shared by editor and Open URL consumers.
use rustpy_settings::web_browsers::{Kind, Profile};
use std::path::PathBuf;
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    System(String),
    Program { program: PathBuf, args: Vec<String> },
}
pub fn validated_url(input: &str) -> Result<String, String> {
    if input.chars().any(char::is_control) {
        return Err("URLs cannot contain control characters".into());
    }
    let url = url::Url::parse(input.trim()).map_err(|e| format!("Invalid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https" | "file") {
        return Err("Use an http, https or file URL".into());
    }
    if url.username() != "" || url.password().is_some() {
        return Err("Do not include credentials in browser URLs".into());
    }
    if matches!(url.scheme(), "http" | "https") && url.host_str().is_none() {
        return Err("URL needs a host".into());
    }
    Ok(url.into())
}
pub fn launch(profile: &Profile, url: &str) -> Result<Launch, String> {
    let url = validated_url(url)?;
    if !profile.enabled {
        return Err("Browser profile is disabled".into());
    }
    if profile.kind == Kind::System {
        return Ok(Launch::System(url));
    }
    if profile.program.trim().is_empty() {
        return Err(format!("Configure the executable for {}", profile.name));
    }
    // Split the template before substituting URL: spaces/metacharacters in a
    // URL cannot become another option or shell command.
    let mut had_url = false;
    let mut args = crate::external_tools::split_template(&profile.arguments)
        .into_iter()
        .map(|(arg, _)| {
            had_url |= arg.contains("$URL$");
            arg.replace("$URL$", &url)
        })
        .collect::<Vec<_>>();
    if !had_url {
        args.push(url);
    }
    let program = PathBuf::from(&profile.program);
    #[cfg(windows)]
    let program = {
        let mut program = program;
        if !program.is_absolute() {
            let relative = match profile.kind {
                Kind::Chrome => Some("Google/Chrome/Application/chrome.exe"),
                Kind::Firefox => Some("Mozilla Firefox/firefox.exe"),
                Kind::Edge => Some("Microsoft/Edge/Application/msedge.exe"),
                _ => None,
            };
            if let Some(relative) = relative {
                for base in ["LOCALAPPDATA", "PROGRAMFILES", "PROGRAMFILES(X86)"] {
                    if let Some(base) = std::env::var_os(base) {
                        let path = PathBuf::from(base).join(relative);
                        if path.is_file() {
                            program = path;
                            break;
                        }
                    }
                }
            }
        }
        program
    };
    Ok(Launch::Program { program, args })
}
pub fn file_url(path: &std::path::Path) -> Result<String, String> {
    url::Url::from_file_path(path)
        .map(String::from)
        .map_err(|_| "Use an absolute file path".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls_cannot_inject_browser_options_or_shell_arguments() {
        let p = Profile {
            program: "browser".into(),
            arguments: "--new-window $URL$".into(),
            ..Default::default()
        };
        let Launch::Program { args, .. } =
            launch(&p, "https://example.org/?q=hello%20world&next=--private").unwrap()
        else {
            panic!()
        };
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "--new-window");
        assert!(args[1].contains("&next=--private"));
    }
    #[test]
    fn active_and_credential_urls_are_rejected() {
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "https://user:secret@example.org/",
            "https://example.org/\n--flag",
        ] {
            assert!(validated_url(url).is_err());
        }
    }
}
