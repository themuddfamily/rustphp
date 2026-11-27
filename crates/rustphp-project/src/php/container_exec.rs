//! Owned execution in an existing immutable container. App stdin EOF is a
//! separate frame from owner/lease loss; cancellation never stops a container.
use super::remote::{CommandLine, ContainerExecTarget};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
const SPEC: &str = "RUSTPHP_CONTAINER_EXEC_SPEC";
pub const HELPER_FLAG: &str = "--rustphp-container-exec";
#[derive(Clone, Serialize, Deserialize)]
struct Launch {
    target: ContainerExecTarget,
    argv: Vec<String>,
    cwd: Option<String>,
}

pub(super) fn command_line(
    target: &ContainerExecTarget,
    argv: Vec<String>,
    cwd: Option<String>,
    local_cwd: Option<&Path>,
) -> Result<CommandLine, String> {
    target.validate()?;
    if argv.is_empty() || argv.iter().any(|arg| arg.contains('\0')) {
        return Err("Invalid container command arguments".into());
    }
    let spec = serde_json::to_string(&Launch {
        target: target.clone(),
        argv,
        cwd,
    })
    .map_err(|_| "Cannot encode owned container execution")?;
    if spec.len() > 65536 {
        return Err("Container execution plan exceeds 64 KiB".into());
    }
    Ok(CommandLine {
        program: helper_program()?,
        args: vec![HELPER_FLAG.into()],
        cwd: local_cwd.map(Path::to_path_buf),
        env: vec![(SPEC.into(), spec)],
        password_key: None,
    })
}
/// The executable that runs the owned container execution: this RustPHP
/// binary, or the absolute `rustphp` named by `RUSTPHP_CONTAINER_EXEC_HELPER`
/// (in-process IDE tests run inside a test harness that has no helper mode).
fn helper_program() -> Result<PathBuf, String> {
    if let Some(helper) = std::env::var_os("RUSTPHP_CONTAINER_EXEC_HELPER")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
    {
        return Ok(helper);
    }
    std::env::current_exe().map_err(|_| "Cannot locate RustPHP execution helper".into())
}
fn hex(bytes: &[u8]) -> String {
    const H: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(H[(byte >> 4) as usize] as char);
        out.push(H[(byte & 15) as usize] as char);
    }
    out
}
fn unhex(text: &str) -> Result<Vec<u8>, String> {
    if text.len() > 16384 || !text.len().is_multiple_of(2) {
        return Err("Invalid container output frame size".into());
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |b: u8| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            };
            Ok(digit(pair[0]).ok_or("Invalid container frame")? * 16
                + digit(pair[1]).ok_or("Invalid container frame")?)
        })
        .collect()
}

// PHP 5.6 syntax. The guard owns a fresh/proven process group and kills that
// group only after flushing the child's exit frame. Nothing targets PID 1.
const GUARD: &str = r#"
if(!function_exists('json_encode')||!function_exists('json_decode')){fwrite(STDERR,"Container execution requires PHP JSON/proc_open/POSIX support\n");exit(126);}
$owned=false;$closed=false;$child=null;$pipes=array();
$cleanup=function()use(&$owned,&$closed,&$child,&$pipes){if($closed)return;$closed=true;if(is_resource($child)){@proc_terminate($child,9);}foreach($pipes as $pipe){if(is_resource($pipe))@fclose($pipe);}if($owned){@posix_kill(-posix_getpgrp(),9);}if(is_resource($child))@proc_close($child);};
register_shutdown_function($cleanup);
$send=function($kind,$data){$line=json_encode(array('kind'=>$kind,'data'=>$data));if($line===false||@fwrite(STDOUT,$line."\n")===false)exit(125);fflush(STDOUT);};
try{
 if(!function_exists('json_decode')||!function_exists('proc_open')||!function_exists('posix_setsid')||!function_exists('posix_kill'))throw new Exception('Container execution requires PHP JSON/proc_open/POSIX support');
 if(posix_getpgrp()!==getmypid()&&@posix_setsid()===-1)throw new Exception('Cannot own container execution process group');$owned=posix_getpgrp()===getmypid();if(!$owned)throw new Exception('Container execution process group was not isolated');
 $line=fgets(STDIN,1048577);if($line===false||strlen($line)>1048576||substr($line,-1)!=="\n")throw new Exception('Invalid container launch frame');$c=json_decode($line,true);if(!is_array($c)||!isset($c['argv'])||!is_array($c['argv'])||count($c['argv'])===0)throw new Exception('Invalid container launch arguments');
 // Probe only after an authorized execution enters this guard. The shell and
 // every descendant stay in the owned group; timeout/error kills that group.
 $environment=isset($c['env'])?$c['env']:array();$ownerFrames='';
 // Like `docker exec`, the execution user's HOME (Composer, npm and
 // friends need it): the image environment rarely defines one.
 if(!isset($environment['HOME'])){$account=function_exists('posix_getpwuid')?@posix_getpwuid(posix_geteuid()):false;$environment['HOME']=is_array($account)&&isset($account['dir'])&&$account['dir']!==''?$account['dir']:'/';}
 if(isset($c['probe'])&&$c['probe']!=='none'){
  if(!function_exists('posix_getpwuid')||!function_exists('posix_geteuid'))throw new Exception('Dev Container user environment probe requires POSIX account lookup');
  $account=posix_getpwuid(posix_geteuid());$shell=is_array($account)&&isset($account['shell'])?$account['shell']:'';
  if($shell===''||$shell[0]!=='/'||preg_match('/[\x00-\x1f\x7f]/',$shell))throw new Exception('Cannot determine Dev Container user default shell');
  $mode=$c['probe'];$flags=$mode==='interactiveShell'?'-ic':($mode==='loginShell'?'-lc':($mode==='loginInteractiveShell'?'-lic':null));if($flags===null)throw new Exception('Invalid Dev Container user environment probe');
  if(isset($account['dir']))$environment['HOME']=$account['dir'];if(isset($account['name'])){$environment['USER']=$account['name'];$environment['LOGNAME']=$account['name'];}$environment['SHELL']=$shell;
  $quote=function($text){return "'".str_replace("'","'\"'\"'",$text)."'";};
  $probeCommand='exec '.$quote($shell).' '.$flags.' '.$quote("printf '\\000RUSTPHP_ENV\\000'; env -0");
  $child=@proc_open($probeCommand,array(0=>array('pipe','r'),1=>array('pipe','w'),2=>array('pipe','w')),$pipes,isset($c['cwd'])?$c['cwd']:null,$environment);if(!is_resource($child))throw new Exception('Cannot launch Dev Container user environment probe');
  fclose($pipes[0]);unset($pipes[0]);stream_set_blocking(STDIN,false);stream_set_blocking($pipes[1],false);stream_set_blocking($pipes[2],false);$output='';$total=0;$deadline=microtime(true)+10;$status=null;
  while(true){$incoming=fread(STDIN,8192);if($incoming===false||($incoming===''&&feof(STDIN)))throw new Exception('Container execution owner disconnected during environment probe');$ownerFrames.=$incoming;if(strlen($ownerFrames)>1048576)throw new Exception('Container input during environment probe exceeds bound');foreach(array(1,2) as $i){$chunk=stream_get_contents($pipes[$i],8192);if($chunk!==false){$total+=strlen($chunk);if($total>1048576)throw new Exception('Dev Container user environment probe exceeds output bound');if($i===1)$output.=$chunk;}}$status=proc_get_status($child);if(!$status['running'])break;if(microtime(true)>$deadline)throw new Exception('Dev Container user environment probe timed out');usleep(10000);}
  foreach(array(1,2) as $i){$chunk=stream_get_contents($pipes[$i],1048577);if($chunk!==false){$total+=strlen($chunk);if($i===1)$output.=$chunk;}fclose($pipes[$i]);}if($total>1048576)throw new Exception('Dev Container user environment probe exceeds output bound');$pipes=array();proc_close($child);$child=null;
  if($status['exitcode']!==0)throw new Exception('Dev Container user environment probe failed');
  $marker="\0RUSTPHP_ENV\0";$at=strrpos($output,$marker);if($at===false)throw new Exception('Dev Container user environment probe returned invalid output');
  foreach(explode("\0",substr($output,$at+strlen($marker))) as $entry){$eq=strpos($entry,'=');if($eq!==false&&$eq>0)$environment[substr($entry,0,$eq)]=substr($entry,$eq+1);}
 }
 if(isset($c['remote_env']))foreach($c['remote_env'] as $key=>$value){if($value===null)unset($environment[$key]);else $environment[$key]=$value;}
 $words=array();foreach($c['argv'] as $arg){if(!is_string($arg)||strpos($arg,"\0")!==false)throw new Exception('Invalid container command argument');$words[]="'".str_replace("'", "'\"'\"'", $arg)."'";}
 $child=@proc_open('exec '.implode(' ',$words),array(0=>array('pipe','r'),1=>array('pipe','w'),2=>array('pipe','w')),$pipes,isset($c['cwd'])?$c['cwd']:null,$environment);if(!is_resource($child))throw new Exception('Cannot launch the owned container process');
 foreach($pipes as $pipe)stream_set_blocking($pipe,false);stream_set_blocking(STDIN,false);$buffer=$ownerFrames;$input='';$eof=false;$lease=microtime(true);$exit=null;
 while(true){
  $s=proc_get_status($child);if(!$s['running']){$exit=$s['exitcode']>=0?$s['exitcode']:(!empty($s['signaled'])?128+(int)$s['termsig']:125);foreach(array(1,2) as $i){for($j=0;$j<128;$j++){$out=stream_get_contents($pipes[$i],8192);if($out===false||$out==='')break;$send($i===1?'stdout':'stderr',bin2hex($out));}}break;}
  if(microtime(true)-$lease>15)throw new Exception('Container execution owner lease expired');
  $read=array(STDIN);foreach(array(1,2) as $i)if(!feof($pipes[$i]))$read[]=$pipes[$i];$write=$input!==''&&isset($pipes[0])?array($pipes[0]):array();$except=array();if(@stream_select($read,$write,$except,0,200000)===false)throw new Exception('Container execution channel failed');
  foreach($read as $pipe){if($pipe===STDIN){$chunk=fread(STDIN,8192);if($chunk===false||($chunk===''&&feof(STDIN)))throw new Exception('Container execution owner disconnected');$buffer.=$chunk;if(strlen($buffer)>1048576)throw new Exception('Container input frame exceeds bound');while(($at=strpos($buffer,"\n"))!==false){$frame=json_decode(substr($buffer,0,$at),true);$buffer=substr($buffer,$at+1);if(!is_array($frame)||!isset($frame['kind']))throw new Exception('Invalid container input frame');$lease=microtime(true);if($frame['kind']==='input'){$decoded=@hex2bin($frame['data']);if($decoded===false||$eof||strlen($input)+strlen($decoded)>65536)throw new Exception('Container input exceeds bound');$input.=$decoded;}elseif($frame['kind']==='eof'){$eof=true;}elseif($frame['kind']!=='heartbeat')throw new Exception('Unknown container input frame');}}else{$out=fread($pipe,8192);if($out!==false&&$out!=='')$send($pipe===$pipes[1]?'stdout':'stderr',bin2hex($out));}}
  if($input!==''&&$write){$n=@fwrite($pipes[0],$input);if($n===false)throw new Exception('Container input write failed');$input=substr($input,$n);}if($eof&&$input===''&&isset($pipes[0])){fclose($pipes[0]);unset($pipes[0]);}
 }
 $send('exit',(string)max(0,(int)$exit));
}catch(Exception $e){$send('error',$e->getMessage());}
$cleanup();
"#;

fn docker(target: &ContainerExecTarget) -> Command {
    let mut command = Command::new(
        target
            .docker
            .clone()
            .unwrap_or_else(|| PathBuf::from("docker")),
    );
    command.args(["--context", &target.context]);
    command
        .env_remove("DOCKER_HOST")
        .env_remove("DOCKER_CONTEXT");
    command
}
fn metadata(mut command: Command) -> Result<serde_json::Value, String> {
    command.stdin(Stdio::null());
    let bytes = crate::probe::command_output(command, Duration::from_secs(10))
        .map_err(|_| "Cannot verify configured container identity".to_string())?;
    serde_json::from_slice(&bytes).map_err(|_| "Invalid container identity metadata".into())
}
fn helper(mut spec: Launch) -> Result<i32, String> {
    spec.target.validate()?;
    let local_environment: std::collections::BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let mut context = docker(&spec.target);
    context.args(["context", "inspect", &spec.target.context]);
    let context = metadata(context)?;
    if context[0]["Endpoints"]["docker"]["Host"].as_str() != Some(spec.target.daemon_host.as_str())
    {
        return Err("Docker context endpoint changed; refresh the interpreter".into());
    }
    let mut inspect = docker(&spec.target);
    inspect.args(["inspect", "--type", "container", &spec.target.container_id]);
    let info = metadata(inspect)?;
    if info[0]["Id"].as_str() != Some(spec.target.container_id.as_str())
        || info[0]["State"]["Running"] != true
    {
        return Err(
            "The selected immutable container is not running; refresh after starting it yourself"
                .into(),
        );
    }
    let env: std::collections::BTreeMap<String, String> = info[0]["Config"]["Env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .as_str()?
                .split_once('=')
                .map(|(key, value)| (key.into(), value.into()))
        })
        .collect();
    if let Some(settings) = &spec.target.devcontainer_environment {
        if let Some(user) = settings.resolve_user(&spec.target, &env, |name| {
            local_environment.get(name).cloned()
        })? {
            spec.target.user = Some(user);
        }
    }
    spec.target.validate()?;
    let remote_env = spec
        .target
        .devcontainer_environment
        .as_ref()
        .map(|settings| {
            settings.resolve(&spec.target, &env, |name| {
                local_environment.get(name).cloned()
            })
        })
        .transpose()?
        .unwrap_or_default();
    let probe = spec
        .target
        .devcontainer_environment
        .as_ref()
        .map(|settings| settings.user_env_probe.as_str())
        .unwrap_or("none");
    let config =
        serde_json::to_vec(&serde_json::json!({"argv":spec.argv,"cwd":spec.cwd,"env":env,"remote_env":remote_env,"probe":probe}))
            .map_err(|_| "Cannot encode container input")?;
    if config.len() > 1048576 {
        return Err("Container launch environment exceeds 1 MiB".into());
    }
    let mut command = docker(&spec.target);
    command.args(["exec", "-i"]);
    if let Some(user) = &spec.target.user {
        command.args(["--user", user]);
    }
    if let Some(cwd) = &spec.cwd {
        command.args(["--workdir", cwd]);
    }
    for name in [
        "XDEBUG_MODE",
        "XDEBUG_CONFIG",
        "XDEBUG_SESSION",
        "XDEBUG_TRIGGER",
        "QUERY_STRING",
    ] {
        command.args([
            "-e",
            &format!("{name}={}", if name == "XDEBUG_MODE" { "off" } else { "" }),
        ]);
    }
    command
        .arg(&spec.target.container_id)
        .arg(&spec.target.control_php)
        .args([
            "-dauto_prepend_file=",
            "-dauto_append_file=",
            "-dxdebug.start_with_request=no",
            "-dxdebug.remote_enable=0",
            "-r",
            GUARD,
        ]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    rustphp_core::process_tree::ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|_| "Cannot start owned container transport")?;
    let tree = match rustphp_core::process_tree::ProcessTree::new(&mut child) {
        Ok(tree) => tree,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cannot own container transport".into());
        }
    };
    let prepared = (|| -> Result<_, String> {
        let input = Arc::new(Mutex::new(
            child.stdin.take().ok_or("Missing container input")?,
        ));
        {
            let mut pipe = input.lock().map_err(|_| "Container input poisoned")?;
            pipe.write_all(&config)
                .and_then(|_| pipe.write_all(b"\n"))
                .and_then(|_| pipe.flush())
                .map_err(|_| "Container launch channel closed")?;
        }
        Ok(input)
    })();
    let input = match prepared {
        Ok(input) => input,
        Err(error) => {
            tree.force(&mut child);
            let _ = child.wait();
            return Err(error);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let heartbeat_stop = stop.clone();
    let heartbeat_input = input.clone();
    let heartbeat = std::thread::spawn(move || {
        while !heartbeat_stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(100));
            if heartbeat_stop.load(Ordering::Acquire) {
                break;
            }
            if let Ok(mut pipe) = heartbeat_input.lock() {
                if pipe
                    .write_all(b"{\"kind\":\"heartbeat\"}\n")
                    .and_then(|_| pipe.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    let stdin_input = input.clone();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut bytes = [0; 4096];
        loop {
            let count = stdin.read(&mut bytes).unwrap_or_default();
            let frame = if count == 0 {
                serde_json::json!({"kind":"eof"})
            } else {
                serde_json::json!({"kind":"input","data":hex(&bytes[..count])})
            };
            let result = stdin_input.lock().ok().and_then(|mut pipe| {
                serde_json::to_writer(&mut *pipe, &frame)
                    .ok()
                    .and_then(|_| pipe.write_all(b"\n").ok())
                    .and_then(|_| pipe.flush().ok())
            });
            if result.is_none() || count == 0 {
                break;
            }
        }
    });
    let result = (|| {
        let mut output =
            std::io::BufReader::new(child.stdout.take().ok_or("Missing container output")?);
        loop {
            let mut line = Vec::new();
            let n = std::io::Read::by_ref(&mut output)
                .take(32769)
                .read_until(b'\n', &mut line)
                .map_err(|_| "Container output failed")?;
            if n == 0 {
                return Err("Container execution ended without an exit frame".into());
            }
            if n > 32768 || line.last() != Some(&b'\n') {
                return Err("Container output frame exceeds bound".into());
            }
            let frame: serde_json::Value =
                serde_json::from_slice(&line).map_err(|_| "Invalid container output frame")?;
            match frame["kind"].as_str() {
                Some("stdout") | Some("stderr") => {
                    let bytes = unhex(
                        frame["data"]
                            .as_str()
                            .ok_or("Missing container output bytes")?,
                    )?;
                    if frame["kind"] == "stdout" {
                        std::io::stdout()
                            .write_all(&bytes)
                            .and_then(|_| std::io::stdout().flush())
                            .map_err(|_| "Container stdout closed")?;
                    } else {
                        std::io::stderr()
                            .write_all(&bytes)
                            .and_then(|_| std::io::stderr().flush())
                            .map_err(|_| "Container stderr closed")?;
                    }
                }
                Some("exit") => {
                    return frame["data"]
                        .as_str()
                        .and_then(|code| code.parse::<i32>().ok())
                        .ok_or("Invalid container exit code".into())
                }
                Some("error") => {
                    return Err(frame["data"]
                        .as_str()
                        .unwrap_or("Container execution failed")
                        .to_string())
                }
                _ => return Err("Unknown container output frame".into()),
            }
        }
    })();
    stop.store(true, Ordering::Release);
    tree.force(&mut child);
    let _ = child.wait();
    drop(input);
    let _ = heartbeat.join();
    result
}
/// Call before normal CLI parsing/logging; this mode never opens an IDE window.
pub fn helper_main() -> Option<i32> {
    if std::env::args().nth(1).as_deref() != Some(HELPER_FLAG) {
        return None;
    }
    let spec = std::env::var(SPEC).ok();
    std::env::remove_var(SPEC);
    Some(
        match spec
            .filter(|spec| spec.len() <= 65536)
            .and_then(|spec| serde_json::from_str(&spec).ok())
            .ok_or("Missing private container execution plan".to_string())
            .and_then(helper)
        {
            Ok(code) => code,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> ContainerExecTarget {
        ContainerExecTarget {
            container_id: "a".repeat(64),
            context: "default".into(),
            daemon_host: "unix:///var/run/docker.sock".into(),
            docker: None,
            user: Some("1000:1000".into()),
            workspace_root: "/app".into(),
            workspace_local: crate::test_paths::abs("/project"),
            control_php: "php".into(),
            devcontainer_environment: None,
        }
    }
    #[test]
    fn private_launch_plan_keeps_credential_environment_out_of_arguments_and_logs() {
        let line = command_line(
            &target(),
            vec![
                "env".into(),
                "TOKEN=fixture-secret".into(),
                "php".into(),
                "-r".into(),
                "echo 'ok';".into(),
            ],
            Some("/app".into()),
            None,
        )
        .unwrap();
        assert_eq!(line.args, [HELPER_FLAG]);
        assert!(!line.display().contains("fixture-secret"));
        assert!(line
            .env
            .iter()
            .any(|(name, value)| name == SPEC && value.contains("fixture-secret")));
        let restored: Launch = serde_json::from_str(&line.env[0].1).unwrap();
        assert_eq!(restored.target.container_id, "a".repeat(64));
        assert_eq!(restored.cwd.as_deref(), Some("/app"));
    }
    #[test]
    fn guard_distinguishes_input_eof_from_owner_loss_and_owns_only_its_group() {
        assert!(GUARD.contains("$frame['kind']==='eof'"));
        assert!(GUARD.contains("$eof=true"));
        assert!(GUARD.contains("owner disconnected"));
        assert!(GUARD.contains("owner lease expired"));
        assert!(GUARD.contains("-posix_getpgrp()"));
        assert!(!GUARD.contains("docker stop"));
        assert!(!GUARD.contains("docker rm"));
        assert!(!GUARD.contains("??"));
    }
    #[test]
    fn declared_users_resolve_against_captured_environment_and_revalidate_identity() {
        use super::super::devcontainer_environment::Environment;
        let target = target();
        let container = [("EXEC_USER".into(), "developer".into())].into();
        for (declaration, expected) in [
            (
                "${localEnv:EXEC_UID:1000}:${containerEnv:GROUP:1000}",
                "2000:1000",
            ),
            ("${containerEnv:EXEC_USER}", "developer"),
            ("${localWorkspaceFolderBasename}", "project"),
            ("${containerWorkspaceFolderBasename}", "app"),
        ] {
            let environment =
                Environment::from_layers(&[serde_json::json!({"remoteUser":declaration})])
                    .unwrap()
                    .0;
            let resolved = environment
                .resolve_user(&target, &container, |name| {
                    (name == "EXEC_UID").then(|| "2000".into())
                })
                .unwrap();
            assert_eq!(resolved.as_deref(), Some(expected));
            assert_eq!(environment.execution_user.as_deref(), Some(declaration));
        }
        for declaration in [
            "${localWorkspaceFolder}",
            "${containerWorkspaceFolder}",
            "${localEnv:MISSING}",
            "${unsupported:USER}",
        ] {
            let environment =
                Environment::from_layers(&[serde_json::json!({"containerUser":declaration})])
                    .unwrap()
                    .0;
            assert!(environment
                .resolve_user(&target, &container, |_| None)
                .is_err());
        }
        let environment =
            Environment::from_layers(&[serde_json::json!({"remoteUser":"${localEnv:EXEC_USER}"})])
                .unwrap()
                .0;
        assert!(environment
            .resolve_user(&target, &container, |_| Some("--privileged".into()))
            .is_err());
        assert!(environment
            .resolve_user(&target, &container, |_| Some("user\nsecret".into()))
            .is_err());
        let mut edited = target.clone();
        edited.devcontainer_environment = Some(environment);
        edited.set_declared_user("${containerEnv:EXEC_USER}");
        assert_eq!(edited.declared_user(), Some("${containerEnv:EXEC_USER}"));
        assert!(edited.user.is_none());
        edited.validate().unwrap();
        edited.set_declared_user("1001:1002");
        assert_eq!(edited.user.as_deref(), Some("1001:1002"));
        assert_eq!(
            edited
                .devcontainer_environment
                .as_ref()
                .unwrap()
                .execution_user
                .as_deref(),
            Some("1001:1002")
        );
        edited.set_declared_user("");
        assert!(edited.declared_user().is_none());
    }
    #[test]
    fn devcontainer_probe_is_bounded_owned_and_keeps_explicit_environment_last() {
        assert!(GUARD.contains("posix_getpwuid(posix_geteuid())"));
        assert!(GUARD.contains("microtime(true)+10"));
        assert!(GUARD.contains("$total>1048576"));
        assert!(GUARD.contains("owner disconnected during environment probe"));
        assert!(GUARD.contains("$buffer=$ownerFrames"));
        assert!(
            GUARD.find("$c['remote_env']").unwrap()
                < GUARD
                    .find("Cannot launch the owned container process")
                    .unwrap()
        );
        let target = target();
        let (environment, _) = super::super::devcontainer_environment::Environment::from_layers(&[
            serde_json::json!({"remoteEnv":{"PATH":"${containerEnv:PATH}:/tools", "TOKEN":"${localEnv:TOKEN:missing}", "WORK":"${containerWorkspaceFolder}","REMOVE":null},"userEnvProbe":"none"})
        ]).unwrap();
        let values = environment
            .resolve(&target, &[("PATH".into(), "/bin".into())].into(), |name| {
                (name == "TOKEN").then(|| "not-persisted".into())
            })
            .unwrap();
        assert_eq!(values["PATH"].as_deref(), Some("/bin:/tools"));
        assert_eq!(values["TOKEN"].as_deref(), Some("not-persisted"));
        assert_eq!(values["WORK"].as_deref(), Some("/app"));
        assert_eq!(values["REMOVE"], None);
        assert!(!serde_json::to_string(&environment)
            .unwrap()
            .contains("not-persisted"));
        let bad = super::super::devcontainer_environment::Environment::from_layers(&[
            serde_json::json!({"remoteEnv":{"X":"${unknown:VALUE}"}}),
        ])
        .unwrap()
        .0;
        assert!(bad.resolve(&target, &Default::default(), |_| None).is_err());
    }
    #[test]
    fn binary_frames_roundtrip_and_reject_unbounded_or_invalid_data() {
        let bytes = [0, 255, 10, 13, 128];
        assert_eq!(unhex(&hex(&bytes)).unwrap(), bytes);
        assert!(unhex("x0").is_err());
        assert!(unhex(&"aa".repeat(8193)).is_err());
    }
    #[test]
    fn shared_container_mapping_cannot_retarget_an_unrelated_project() {
        let interpreter = super::super::PhpInterpreter::remote(
            "running",
            super::super::PhpTarget::ContainerExec(target()),
            "php",
        );
        assert!(interpreter
            .command_line(
                &crate::test_paths::abs("/other"),
                &["script.php".into()],
                Some(&crate::test_paths::abs("/other"))
            )
            .is_err());
        let line = interpreter
            .command_line(
                &crate::test_paths::abs("/project"),
                &[crate::test_paths::abs_str("/project/script.php")],
                Some(&crate::test_paths::abs("/project")),
            )
            .unwrap();
        let launch: Launch = serde_json::from_str(&line.env[0].1).unwrap();
        assert_eq!(launch.argv, ["php", "/app/script.php"]);
    }
}
