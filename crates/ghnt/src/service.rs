//! User-level service installer (`ghnt service install|uninstall|status|print`)
//! supporting Linux `systemd --user` units and macOS `launchd` LaunchAgents.

use crate::config::expand_tilde;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SYSTEMD_UNIT_NAME: &str = "ghnt.service";
pub const LAUNCHD_LABEL: &str = "io.ghnt.agent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceTarget {
    Systemd,
    Launchd,
}

impl ServiceTarget {
    pub fn host_default() -> Self {
        if cfg!(target_os = "macos") {
            ServiceTarget::Launchd
        } else {
            ServiceTarget::Systemd
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "systemd" | "linux" => Ok(ServiceTarget::Systemd),
            "launchd" | "macos" | "darwin" => Ok(ServiceTarget::Launchd),
            other => Err(format!(
                "unsupported service target {other:?} (expected systemd or launchd)"
            )),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ServiceTarget::Systemd => "systemd (user)",
            ServiceTarget::Launchd => "launchd (LaunchAgent)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServiceSpec {
    pub target: ServiceTarget,
    pub bin_path: PathBuf,
    pub config_path: Option<PathBuf>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub scan_agents: bool,
    pub upstream: Option<String>,
    pub proxy_port: Option<u16>,
    pub env_file: Option<PathBuf>,
    pub out_path: Option<PathBuf>,
}

impl ServiceSpec {
    pub fn default_unit_path(target: ServiceTarget) -> PathBuf {
        match target {
            ServiceTarget::Systemd => {
                let base = env::var("XDG_CONFIG_HOME")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| expand_tilde(s.trim()))
                    .unwrap_or_else(|| expand_tilde("~/.config"));
                base.join("systemd").join("user").join(SYSTEMD_UNIT_NAME)
            }
            ServiceTarget::Launchd => {
                expand_tilde("~/Library/LaunchAgents").join(format!("{LAUNCHD_LABEL}.plist"))
            }
        }
    }

    pub fn resolved_unit_path(&self) -> PathBuf {
        self.out_path
            .clone()
            .unwrap_or_else(|| Self::default_unit_path(self.target))
    }

    pub fn build_argv(&self) -> Result<Vec<String>, String> {
        let bin = self.bin_path.to_string_lossy().to_string();
        validate_no_ctrl(&bin, "binary path")?;
        let mut argv = vec![bin, "serve".to_string()];
        if let Some(ref cfg) = self.config_path {
            let s = cfg.to_string_lossy().to_string();
            validate_no_ctrl(&s, "config path")?;
            argv.push("--config".to_string());
            argv.push(s);
        }
        if let Some(ref host) = self.host {
            validate_no_ctrl(host, "host")?;
            argv.push("--host".to_string());
            argv.push(host.clone());
        }
        if let Some(port) = self.port {
            argv.push("--port".to_string());
            argv.push(port.to_string());
        }
        if self.scan_agents {
            argv.push("--scan-agents".to_string());
        }
        if let Some(ref up) = self.upstream {
            validate_no_ctrl(up, "upstream")?;
            argv.push("--upstream".to_string());
            argv.push(up.clone());
        }
        if let Some(pp) = self.proxy_port {
            argv.push("--proxy-port".to_string());
            argv.push(pp.to_string());
        }
        Ok(argv)
    }

    pub fn render(&self) -> Result<String, String> {
        match self.target {
            ServiceTarget::Systemd => self.render_systemd(),
            ServiceTarget::Launchd => self.render_launchd(),
        }
    }

    fn render_systemd(&self) -> Result<String, String> {
        let argv = self.build_argv()?;
        let exec_start = argv
            .iter()
            .map(|a| systemd_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        let env_line = if let Some(ref ef) = self.env_file {
            let s = ef.to_string_lossy().to_string();
            validate_no_ctrl(&s, "env_file")?;
            // Fail closed (no leading `-`): if an auth/secret EnvironmentFile is missing or
            // unreadable, systemd must refuse to start rather than starting unauthenticated.
            format!("EnvironmentFile={}\n", systemd_quote(&s))
        } else {
            String::new()
        };

        Ok(format!(
            "[Unit]\n\
             Description=GHNT — Local LLM Observability Dashboard\n\
             After=network-online.target default.target\n\
             \n\
             [Service]\n\
             Type=simple\n\
             WorkingDirectory=%h\n\
             Environment=\"PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\"\n\
             {env_line}\
             ExecStart={exec_start}\n\
             Restart=on-failure\n\
             RestartSec=3\n\
             Nice=10\n\
             NoNewPrivileges=true\n\
             StandardOutput=journal\n\
             StandardError=journal\n\
             \n\
             [Install]\n\
             WantedBy=default.target\n"
        ))
    }

    fn render_launchd(&self) -> Result<String, String> {
        if self.env_file.is_some() {
            return Err(
                "launchd does not support --env-file natively (refusing to silently ignore auth/secret files); configure [auth] bearer_token_file in ghnt.toml (chmod 600) instead".to_string(),
            );
        }
        let argv = self.build_argv()?;
        let mut args_xml = String::new();
        for arg in &argv {
            args_xml.push_str(&format!("    <string>{}</string>\n", xml_escape(arg)));
        }
        let log_dir = expand_tilde("~/Library/Logs");
        let stdout_log = log_dir.join("ghnt.log").to_string_lossy().to_string();
        let stderr_log = log_dir.join("ghnt.err.log").to_string_lossy().to_string();

        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
               <key>Label</key>\n\
               <string>{LAUNCHD_LABEL}</string>\n\
               <key>ProgramArguments</key>\n\
               <array>\n\
             {args_xml}\
               </array>\n\
               <key>RunAtLoad</key>\n\
               <true/>\n\
               <key>KeepAlive</key>\n\
               <dict>\n\
                 <key>SuccessfulExit</key>\n\
                 <false/>\n\
               </dict>\n\
               <key>StandardOutPath</key>\n\
               <string>{}</string>\n\
               <key>StandardErrorPath</key>\n\
               <string>{}</string>\n\
             </dict>\n\
             </plist>\n",
            xml_escape(&stdout_log),
            xml_escape(&stderr_log)
        ))
    }
}

fn validate_no_ctrl(s: &str, label: &str) -> Result<(), String> {
    if s.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return Err(format!("{label} contains disallowed newline or NUL byte"));
    }
    Ok(())
}

fn systemd_quote(arg: &str) -> String {
    let needs_quote = arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '$' | '%' | ';'));
    if !needs_quote {
        return arg.to_string();
    }
    let escaped = arg
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

pub fn install_service(
    spec: &ServiceSpec,
    dry_run: bool,
    enable: bool,
    force: bool,
) -> Result<String, String> {
    let rendered = spec.render()?;
    let path = spec.resolved_unit_path();

    if dry_run {
        return Ok(format!(
            "# dry-run: would write {} ({})\n{rendered}",
            path.display(),
            spec.target.label()
        ));
    }

    if path.exists() && !force {
        return Err(format!(
            "{} already exists (pass --force to overwrite)",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    fs::write(&path, &rendered).map_err(|e| format!("failed writing {}: {e}", path.display()))?;

    let mut summary = format!("installed {} ({})", path.display(), spec.target.label());
    if spec.target == ServiceTarget::Launchd && spec.env_file.is_some() {
        summary.push_str(
            "\nnote: launchd does not read EnvironmentFile natively; configure secrets via Keychain or a wrapper script instead of embedding them in the plist.",
        );
    }

    if enable {
        let activate_msg = activate_service(spec.target, &path)?;
        summary.push('\n');
        summary.push_str(&activate_msg);
    } else {
        summary.push_str("\n(skipped enabling service due to --no-enable)");
    }

    Ok(summary)
}

pub fn uninstall_service(
    target: ServiceTarget,
    out_path: Option<&Path>,
    dry_run: bool,
) -> Result<String, String> {
    let path = out_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ServiceSpec::default_unit_path(target));
    if dry_run {
        return Ok(format!(
            "dry-run: would stop/disable and remove {}",
            path.display()
        ));
    }

    let _ = deactivate_service(target, &path);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("failed removing {}: {e}", path.display()))?;
        if target == ServiceTarget::Systemd {
            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
        }
        Ok(format!("removed {}", path.display()))
    } else {
        Ok(format!("{} was not installed", path.display()))
    }
}

pub fn service_status(target: ServiceTarget, out_path: Option<&Path>) -> Result<String, String> {
    let path = out_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ServiceSpec::default_unit_path(target));
    let exists = path.is_file();
    let mut lines = vec![format!(
        "GHNT service ({}): {} [{}]",
        target.label(),
        path.display(),
        if exists { "installed" } else { "not installed" }
    )];

    match target {
        ServiceTarget::Systemd => {
            match Command::new("systemctl")
                .args(["--user", "is-active", SYSTEMD_UNIT_NAME])
                .output()
            {
                Ok(out) => {
                    let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if !state.is_empty() {
                        lines.push(format!("  systemd state: {state}"));
                    } else if !err.is_empty() {
                        lines.push(format!("  systemd: {err}"));
                    }
                }
                Err(e) => lines.push(format!("  systemctl unavailable: {e}")),
            }
        }
        ServiceTarget::Launchd => {
            match Command::new("launchctl")
                .args(["list", LAUNCHD_LABEL])
                .output()
            {
                Ok(out) => {
                    if out.status.success() {
                        lines.push("  launchd state: loaded".to_string());
                    } else {
                        lines.push("  launchd state: not loaded".to_string());
                    }
                }
                Err(e) => lines.push(format!("  launchctl unavailable: {e}")),
            }
        }
    }

    Ok(lines.join("\n"))
}

fn activate_service(target: ServiceTarget, path: &Path) -> Result<String, String> {
    match target {
        ServiceTarget::Systemd => {
            let reload = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .output()
                .map_err(|e| format!("failed running systemctl --user daemon-reload: {e}"))?;
            if !reload.status.success() {
                return Err(format!(
                    "systemctl --user daemon-reload failed: {}",
                    String::from_utf8_lossy(&reload.stderr).trim()
                ));
            }
            let enable = Command::new("systemctl")
                .args(["--user", "enable", "--now", SYSTEMD_UNIT_NAME])
                .output()
                .map_err(|e| format!("failed running systemctl --user enable --now: {e}"))?;
            if !enable.status.success() {
                return Err(format!(
                    "systemctl --user enable --now {SYSTEMD_UNIT_NAME} failed: {}",
                    String::from_utf8_lossy(&enable.stderr).trim()
                ));
            }
            Ok(format!(
                "enabled and started {SYSTEMD_UNIT_NAME} (check: systemctl --user status {SYSTEMD_UNIT_NAME})"
            ))
        }
        ServiceTarget::Launchd => {
            let path_str = path.to_string_lossy().to_string();
            let _ = Command::new("launchctl")
                .args(["unload", "-w", &path_str])
                .output();
            let load = Command::new("launchctl")
                .args(["load", "-w", &path_str])
                .output()
                .map_err(|e| format!("failed running launchctl load: {e}"))?;
            if !load.status.success() {
                return Err(format!(
                    "launchctl load -w {} failed: {}",
                    path.display(),
                    String::from_utf8_lossy(&load.stderr).trim()
                ));
            }
            Ok(format!("loaded launchd agent {LAUNCHD_LABEL}"))
        }
    }
}

fn deactivate_service(target: ServiceTarget, path: &Path) -> Result<(), String> {
    match target {
        ServiceTarget::Systemd => {
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "--now", SYSTEMD_UNIT_NAME])
                .output();
            Ok(())
        }
        ServiceTarget::Launchd => {
            let _ = Command::new("launchctl")
                .args(["unload", "-w", &path.to_string_lossy()])
                .output();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_systemd_and_launchd_safely_and_rejects_injection() {
        let spec = ServiceSpec {
            target: ServiceTarget::Systemd,
            bin_path: PathBuf::from("/home/user/my bin/ghnt"),
            config_path: Some(PathBuf::from("/home/user/.config/ghnt/ghnt.toml")),
            host: Some("0.0.0.0".into()),
            port: Some(8963),
            scan_agents: true,
            upstream: Some("http://127.0.0.1:11434".into()),
            proxy_port: Some(8964),
            env_file: Some(PathBuf::from("/home/user/.config/ghnt/ghnt.env")),
            out_path: None,
        };
        let unit = spec.render().unwrap();
        assert!(unit.contains("ExecStart=\"/home/user/my bin/ghnt\" serve --config /home/user/.config/ghnt/ghnt.toml --host 0.0.0.0 --port 8963 --scan-agents --upstream http://127.0.0.1:11434 --proxy-port 8964"));
        assert!(unit.contains("EnvironmentFile=/home/user/.config/ghnt/ghnt.env"));
        assert!(!unit.contains("EnvironmentFile=-"));
        assert!(unit.contains("NoNewPrivileges=true"));

        // launchd must fail closed if --env-file is passed
        let mut ld_bad = spec.clone();
        ld_bad.target = ServiceTarget::Launchd;
        assert!(ld_bad.render().is_err());

        let mut ld_spec = spec.clone();
        ld_spec.target = ServiceTarget::Launchd;
        ld_spec.env_file = None;
        ld_spec.host = Some("127.0.0.1".into());
        let plist = ld_spec.render().unwrap();
        assert!(plist.contains("<string>io.ghnt.agent</string>"));
        assert!(plist.contains("<string>/home/user/my bin/ghnt</string>"));
        assert!(plist.contains("<string>--scan-agents</string>"));

        // Reject newline injection
        let mut bad = spec.clone();
        bad.host = Some("127.0.0.1\nExecStartPre=/bin/sh".into());
        assert!(bad.render().is_err());

        // Install + uninstall into tempdir without touching host systemd
        let dir = tempfile::tempdir().unwrap();
        let out_file = dir.path().join("ghnt.service");
        let mut tmp_spec = spec;
        tmp_spec.out_path = Some(out_file.clone());
        let msg = install_service(&tmp_spec, false, false, false).unwrap();
        assert!(msg.contains("installed"));
        assert!(out_file.is_file());
        // Refuses overwrite without --force
        assert!(install_service(&tmp_spec, false, false, false).is_err());
        // Overwrites with --force
        assert!(install_service(&tmp_spec, false, false, true).is_ok());
        // Removes cleanly
        let rm = uninstall_service(ServiceTarget::Systemd, Some(&out_file), false).unwrap();
        assert!(rm.contains("removed"));
        assert!(!out_file.exists());
    }
}
