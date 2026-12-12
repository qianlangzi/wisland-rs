use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::LazyLock,
};

use regex::Regex;

use crate::KnowledgeError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTunnelConfig {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub local_port: u16,
    pub remote_port: u16,
    pub key_path: PathBuf,
}

impl Default for SshTunnelConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            user: String::new(),
            port: 22,
            local_port: 18767,
            remote_port: 8766,
            key_path: PathBuf::new(),
        }
    }
}

pub fn build_ssh_args(config: &SshTunnelConfig) -> Vec<String> {
    [
        "-NT",
        "-o",
        "BatchMode=yes",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "LogLevel=ERROR",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "ServerAliveInterval=30",
        "-o",
        "ServerAliveCountMax=3",
        "-i",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([
        config.key_path.to_string_lossy().into_owned(),
        "-p".to_owned(),
        config.port.to_string(),
        "-L".to_owned(),
        format!(
            "127.0.0.1:{}:127.0.0.1:{}",
            config.local_port, config.remote_port
        ),
        format!("{}@{}", config.user.trim(), config.host.trim()),
    ])
    .collect()
}

#[derive(Default)]
pub struct SshTunnel {
    child: Option<Child>,
}

impl SshTunnel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self, config: &SshTunnelConfig) -> Result<(), KnowledgeError> {
        static HOST: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9][A-Za-z0-9.:-]*\z").unwrap());
        static USER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\A[A-Za-z_][A-Za-z0-9_.-]*\z").unwrap());
        if !HOST.is_match(config.host.trim()) || !USER.is_match(config.user.trim()) {
            return Err(KnowledgeError::InvalidInput("invalid SSH host or user"));
        }
        if config.port == 0 || config.local_port == 0 || config.remote_port == 0 {
            return Err(KnowledgeError::InvalidInput("invalid SSH port"));
        }
        let mut config = config.clone();
        if let Ok(path) = config.key_path.strip_prefix("~") {
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .ok_or(KnowledgeError::InvalidInput("cannot expand SSH key path"))?;
            config.key_path = PathBuf::from(home).join(path);
        }
        if !config.key_path.is_file() || config.key_path.to_str().is_none() {
            return Err(KnowledgeError::InvalidInput("select a deployment key file"));
        }
        self.stop()?;
        let mut command = Command::new("ssh");
        command
            .args(build_ssh_args(&config))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        self.child = Some(command.spawn()?);
        Ok(())
    }

    pub fn is_running(&mut self) -> Result<bool, KnowledgeError> {
        Ok(match &mut self.child {
            Some(child) => child.try_wait()?.is_none(),
            None => false,
        })
    }

    pub fn stop(&mut self) -> Result<(), KnowledgeError> {
        if let Some(child) = &mut self.child {
            if child.try_wait()?.is_none() {
                if let Err(error) = child.kill()
                    && child.try_wait()?.is_none()
                {
                    return Err(error.into());
                }
                child.wait()?;
            }
            self.child = None;
        }
        Ok(())
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
