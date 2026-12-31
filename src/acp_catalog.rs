use serde_json::{json, Value};
use std::path::PathBuf;

pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub bin: &'static str,
    pub args: &'static [&'static str],
    pub npx: &'static str,
    pub uvx: &'static str,
    pub home: &'static str,
    pub agent: &'static str,
    pub env: &'static [(&'static str, &'static str)],
    pub needs: &'static str,
    pub hint: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Override,
    Binary(PathBuf),
    Npx,
    Uvx,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub source: Source,
}

pub static CATALOG: &[Entry] = &[
    Entry {
        id: "amp",
        name: "Amp",
        bin: "amp-acp",
        args: &[],
        npx: "amp-acp@0.15.0",
        uvx: "",
        home: "https://github.com/tao12345666333/amp-acp",
        agent: "amp",
        env: &[],
        needs: "",
        hint: "npm install -g amp-acp, plus the Amp CLI signed in with amp login",
    },
    Entry {
        id: "agy",
        name: "Google Antigravity",
        bin: "agy",
        args: &["acp", "--process-per-session"],
        npx: "",
        uvx: "",
        home: "",
        agent: "agy",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "auggie",
        name: "Auggie CLI",
        bin: "auggie",
        args: &["--acp"],
        npx: "@augmentcode/auggie@1.3.1",
        uvx: "",
        home: "https://github.com/augmentcode/auggie",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "autohand",
        name: "Autohand Code",
        bin: "autohand",
        args: &["--acp"],
        npx: "autohand-cli@0.9.16",
        uvx: "",
        home: "https://github.com/autohandai/code-cli",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "bob",
        name: "Bob",
        bin: "bob",
        args: &["acp"],
        npx: "@ibm/bob@2.2.0",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "claude",
        name: "Claude Agent",
        bin: "claude-agent-acp",
        args: &[],
        npx: "@agentclientprotocol/claude-agent-acp@0.120.1",
        uvx: "",
        home: "https://github.com/agentclientprotocol/claude-agent-acp",
        agent: "claude",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "cline",
        name: "Cline",
        bin: "cline",
        args: &["--acp"],
        npx: "cline@3.0.77",
        uvx: "",
        home: "https://github.com/cline/cline",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "codebuddy-code",
        name: "Codebuddy Code",
        bin: "codebuddy",
        args: &["--acp"],
        npx: "@tencent-ai/codebuddy-code@2.192.0",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "codex",
        name: "Codex",
        bin: "codex-acp",
        args: &[],
        npx: "@agentclientprotocol/codex-acp@2.18.0",
        uvx: "",
        home: "https://github.com/agentclientprotocol/codex-acp",
        agent: "codex",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "cortex-code",
        name: "Cortex Code",
        bin: "cortex",
        args: &["acp", "serve"],
        npx: "",
        uvx: "",
        home: "https://docs.snowflake.com/en/user-guide/cortex-code/cortex-code",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "corust-agent",
        name: "Corust Agent",
        bin: "corust-agent-acp",
        args: &[],
        npx: "",
        uvx: "",
        home: "https://github.com/Corust-ai/corust-agent-release",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "crow-cli",
        name: "crow-cli",
        bin: "crow-cli",
        args: &["acp"],
        npx: "",
        uvx: "crow-cli",
        home: "https://github.com/crow-cli/crow-cli",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "cursor",
        name: "Cursor",
        bin: "cursor-agent",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "",
        agent: "cursor",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "deepagents",
        name: "DeepAgents",
        bin: "deepagents-acp",
        args: &[],
        npx: "deepagents-acp@0.1.48",
        uvx: "",
        home: "https://github.com/langchain-ai/deepagentsjs",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "devin",
        name: "Devin",
        bin: "devin",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/CognitionAI/devin-cli",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "dimcode",
        name: "DimCode",
        bin: "dimcode",
        args: &["acp"],
        npx: "dimcode@0.5.50",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "dirac",
        name: "Dirac",
        bin: "dirac",
        args: &["--acp"],
        npx: "dirac-cli@0.6.9",
        uvx: "",
        home: "https://github.com/dirac-run/dirac",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "droid",
        name: "Factory Droid",
        bin: "droid",
        args: &["exec", "--output-format", "acp-daemon"],
        npx: "droid@1.42.0",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "fast-agent",
        name: "fast-agent",
        bin: "fast-agent-acp",
        args: &["-x"],
        npx: "",
        uvx: "fast-agent-acp",
        home: "https://github.com/evalstate/fast-agent",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "gemini",
        name: "Gemini CLI",
        bin: "gemini",
        args: &["--acp"],
        npx: "@google/gemini-cli@0.74.1",
        uvx: "",
        home: "https://github.com/google-gemini/gemini-cli",
        agent: "gemini",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "copilot",
        name: "GitHub Copilot",
        bin: "copilot",
        args: &["--acp"],
        npx: "@github/copilot@1.0.129",
        uvx: "",
        home: "https://github.com/github/copilot-cli",
        agent: "copilot",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "gitlab-duo",
        name: "GitLab Duo",
        bin: "duo",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://gitlab.com/gitlab-org/editor-extensions/gitlab-lsp",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "glm-acp-agent",
        name: "GLM Agent",
        bin: "glm-acp-agent",
        args: &[],
        npx: "glm-acp-agent@1.21.1",
        uvx: "",
        home: "https://github.com/stefandevo/glm-acp-agent",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "goose",
        name: "goose",
        bin: "goose",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/block/goose",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "grok",
        name: "Grok Build",
        bin: "grok",
        args: &["agent", "stdio"],
        npx: "@xai-official/grok@1.0.122",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "harn",
        name: "Harn",
        bin: "harn",
        args: &["serve", "acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/burin-labs/harn",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "junie",
        name: "Junie",
        bin: "junie",
        args: &["--acp=true"],
        npx: "",
        uvx: "",
        home: "https://github.com/JetBrains/junie-acp-release",
        agent: "",
        env: &[],
        needs: "",
        hint: "curl -fsSL https://junie.jetbrains.com/install.sh | sh, or npm install -g @jetbrains/junie-cli and approve its install script",
    },
    Entry {
        id: "kilo",
        name: "Kilo",
        bin: "kilo",
        args: &["acp"],
        npx: "@kilocode/cli@7.11.3",
        uvx: "",
        home: "https://github.com/Kilo-Org/kilocode",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "kimchi",
        name: "Kimchi",
        bin: "kimchi",
        args: &["--mode", "acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/getkimchi/kimchi",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "kimi",
        name: "Kimi CLI (Legacy)",
        bin: "kimi",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/MoonshotAI/kimi-cli",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "kimi-code",
        name: "Kimi Code",
        bin: "kimi-code",
        args: &["acp"],
        npx: "@moonshot-ai/kimi-code@2.12.0 kimi",
        uvx: "",
        home: "https://github.com/MoonshotAI/kimi-code",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "kiro",
        name: "Kiro CLI",
        bin: "kiro-cli",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/kirodotdev/Kiro",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "minimax-code",
        name: "MiniMax Code",
        bin: "minimax-code",
        args: &["acp"],
        npx: "@minimax-ai/code-acp@0.9.4 code-acp",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "minion-code",
        name: "Minion Code",
        bin: "minion-code",
        args: &["acp"],
        npx: "",
        uvx: "--with agent-client-protocol<0.8 minion-code",
        home: "https://github.com/femto/minion-code",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "vibe",
        name: "Mistral Vibe",
        bin: "vibe-acp",
        args: &[],
        npx: "",
        uvx: "",
        home: "https://github.com/mistralai/mistral-vibe",
        agent: "vibe",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "maki",
        name: "Maki",
        bin: "maki",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/tontinton/maki",
        agent: "maki",
        env: &[],
        needs: "",
        hint: "curl -fsSL https://maki.sh/install.sh | sh",
    },
    Entry {
        id: "muse-code",
        name: "Muse Code",
        bin: "muse",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "nova",
        name: "Nova",
        bin: "nova",
        args: &["acp"],
        npx: "@compass-ai/nova@1.1.72",
        uvx: "",
        home: "https://github.com/Compass-Agentic-Platform/nova",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "opencode",
        name: "OpenCode",
        bin: "opencode",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/anomalyco/opencode",
        agent: "opencode",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "pi-acp",
        name: "pi ACP",
        bin: "pi-acp",
        args: &[],
        npx: "pi-acp@0.0.36",
        uvx: "",
        home: "https://github.com/svkozak/pi-acp",
        agent: "pi",
        env: &[],
        needs: "pi",
        hint: "npm install -g --ignore-scripts @earendil-works/pi-coding-agent pi-acp",
    },
    Entry {
        id: "poolside",
        name: "Poolside",
        bin: "pool",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/poolsideai/pool",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "qoder",
        name: "Qoder CLI",
        bin: "qodercli",
        args: &["--acp"],
        npx: "@qoder-ai/qodercli@1.2.8",
        uvx: "",
        home: "",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "qwen",
        name: "Qwen Code",
        bin: "qwen",
        args: &["--acp"],
        npx: "@qwen-code/qwen-code@0.35.0",
        uvx: "",
        home: "https://github.com/QwenLM/qwen-code",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "sigit",
        name: "siGit Code",
        bin: "sigit",
        args: &[],
        npx: "@smbcloud/sigit@1.7.13",
        uvx: "",
        home: "https://github.com/getsigit/sigit",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "stakpak",
        name: "Stakpak",
        bin: "stakpak",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/stakpak/agent",
        agent: "",
        env: &[],
        needs: "",
        hint: "",
    },
    Entry {
        id: "vtcode",
        name: "VT Code",
        bin: "vtcode",
        args: &["acp"],
        npx: "",
        uvx: "",
        home: "https://github.com/vinhnx/VTCode",
        agent: "",
        env: &[("VT_ACP_ENABLED", "1")],
        needs: "",
        hint: "cargo install vtcode, or brew install vinhnx/tap/vtcode",
    },
];

pub fn get(id: &str) -> Option<&'static Entry> {
    CATALOG.iter().find(|e| e.id == id)
}

fn env_key(id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("OVERSEER_ACP_{id}")
}

fn find(bin: &str, path: &str) -> Option<PathBuf> {
    let exts = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
    } else {
        String::new()
    };
    std::env::split_paths(path).find_map(|dir| {
        std::iter::once("")
            .chain(exts.split(';').filter(|e| !e.is_empty()))
            .map(|e| dir.join(format!("{bin}{e}")))
            .find(|p| p.is_file())
    })
}

pub fn resolve_with(e: &Entry, path: &str, custom: Option<&str>) -> Option<Launch> {
    if let Some(c) = custom {
        let mut parts = c.split_whitespace().map(String::from);
        let program = parts.next()?;
        return Some(Launch {
            program,
            args: parts.collect(),
            source: Source::Override,
        });
    }
    if !e.needs.is_empty() && find(e.needs, path).is_none() {
        return None;
    }
    let args: Vec<String> = e.args.iter().map(|s| s.to_string()).collect();
    if let Some(p) = find(e.bin, path) {
        return Some(Launch {
            program: p.to_string_lossy().into_owned(),
            args,
            source: Source::Binary(p),
        });
    }
    if !e.npx.is_empty() {
        if let Some(npx) = find("npx", path) {
            let (spec, bin) = e.npx.split_once(' ').unwrap_or((e.npx, e.bin));
            return Some(Launch {
                program: npx.to_string_lossy().into_owned(),
                args: vec![
                    "--yes".into(),
                    format!("--package={spec}"),
                    script_shell().into(),
                    "-c".into(),
                    in_session_dir(bin, e.args, cfg!(windows)),
                ],
                source: Source::Npx,
            });
        }
    }
    if !e.uvx.is_empty() {
        if let Some(uvx) = find("uvx", path) {
            let mut a: Vec<String> = e.uvx.split_whitespace().map(String::from).collect();
            a.extend(args);
            return Some(Launch {
                program: uvx.to_string_lossy().into_owned(),
                args: a,
                source: Source::Uvx,
            });
        }
    }
    None
}

pub fn resolve(e: &Entry) -> Option<Launch> {
    let custom = std::env::var(env_key(e.id)).ok();
    resolve_with(
        e,
        &crate::shellenv::path(),
        custom.as_deref().filter(|c| !c.trim().is_empty()),
    )
}

pub const SESSION_DIR: &str = "OVERSEER_SESSION_DIR";

// The line below is written for this shell, whatever script-shell the npm settings of the user name.
fn script_shell() -> &'static str {
    match cfg!(windows) {
        true => "--script-shell=cmd.exe",
        false => "--script-shell=/bin/sh",
    }
}

// npx hands its own -c, --package and --script-shell down as npm_config_* variables, which break any npx the agent runs.
// Without NoDefaultCurrentDirectoryInExePath, cmd.exe prefers a program of the session folder over the one npx picked.
fn in_session_dir(bin: &str, args: &[&str], windows: bool) -> String {
    let words = std::iter::once(bin).chain(args.iter().copied());
    if windows {
        let run: Vec<String> = words.map(|w| format!("\"{w}\"")).collect();
        format!(
            "cd /d \"%{SESSION_DIR}%\" && (set \"npm_config_call=\" & set \"npm_config_package=\" & set \"npm_config_script_shell=\" & set \"NoDefaultCurrentDirectoryInExePath=1\" & {})",
            run.join(" ")
        )
    } else {
        let run: Vec<String> = words.map(crate::util::shell_quote).collect();
        format!(
            "cd \"${SESSION_DIR}\" && unset npm_config_call npm_config_package npm_config_script_shell && exec {}",
            run.join(" ")
        )
    }
}

fn pkg(spec: &str) -> &str {
    let spec = spec.split_whitespace().next().unwrap_or(spec);
    match spec.rfind('@') {
        Some(i) if i > 0 => &spec[..i],
        _ => spec,
    }
}

pub fn install_hint(e: &Entry) -> String {
    if !e.hint.is_empty() {
        e.hint.to_string()
    } else if !e.npx.is_empty() {
        format!("npm install -g {}", pkg(e.npx))
    } else if !e.uvx.is_empty() {
        let args: Vec<String> = e
            .uvx
            .split_whitespace()
            .map(|t| {
                if t.contains(['<', '>', '=']) {
                    format!("'{t}'")
                } else {
                    t.to_string()
                }
            })
            .collect();
        format!("uv tool install {}", args.join(" "))
    } else if !e.home.is_empty() {
        format!("see {}", e.home)
    } else {
        format!("install {}", e.name)
    }
}

pub fn list_json() -> Value {
    let rows: Vec<Value> = CATALOG
        .iter()
        .map(|e| {
            let l = resolve(e);
            json!({
                "id": e.id,
                "name": e.name,
                "agent": if e.agent.is_empty() { Value::Null } else { json!(e.agent) },
                "installed": matches!(l.as_ref().map(|l| &l.source), Some(Source::Binary(_) | Source::Override)),
                "available": l.is_some(),
                "via": l.as_ref().map(|l| match l.source {
                    Source::Override => "override",
                    Source::Binary(_) => "binary",
                    Source::Npx => "npx",
                    Source::Uvx => "uvx",
                }),
                "install": install_hint(e),
            })
        })
        .collect();
    Value::Array(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str, files: &[&str]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-acp-cat-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in files {
            std::fs::write(d.join(f), "").unwrap();
        }
        d
    }

    #[test]
    fn ids_are_unique_and_launchable() {
        let mut seen = std::collections::HashSet::new();
        for e in CATALOG {
            assert!(seen.insert(e.id), "duplicate {}", e.id);
            assert!(!e.bin.is_empty(), "{} has no bin", e.id);
            assert!(!e.name.is_empty());
        }
        assert!(CATALOG.len() >= 40);
    }

    #[test]
    fn overseer_agents_map_to_known_ids() {
        for e in CATALOG.iter().filter(|e| !e.agent.is_empty()) {
            assert!(crate::agents::get(e.agent).is_some(), "{}", e.agent);
        }
    }

    #[test]
    fn every_npx_entry_names_an_exact_version() {
        for e in CATALOG.iter().filter(|e| !e.npx.is_empty()) {
            let spec = e.npx.split_whitespace().next().unwrap();
            let version = spec.rsplit_once('@').map_or("", |(_, v)| v);
            let numbers: Vec<_> = version.split('.').collect();
            assert!(
                numbers.len() == 3 && numbers.iter().all(|n| n.parse::<u32>().is_ok()),
                "{}: {spec}",
                e.id
            );
            assert!(!install_hint(e).contains(version), "{}", e.id);
        }
        assert_eq!(pkg("@scope/name@1.2.3"), "@scope/name");
        assert_eq!(pkg("@scope/name"), "@scope/name");
    }

    #[test]
    fn uvx_entry_keeps_its_extra_arguments() {
        let d = tmp("uvx-with", &["uvx"]);
        let e = get("minion-code").unwrap();
        let l = resolve_with(e, d.to_str().unwrap(), None).unwrap();
        assert_eq!(l.source, Source::Uvx);
        assert_eq!(
            l.args,
            vec!["--with", "agent-client-protocol<0.8", "minion-code", "acp"]
        );
        assert_eq!(
            install_hint(e),
            "uv tool install --with 'agent-client-protocol<0.8' minion-code"
        );
    }

    #[test]
    fn npx_entry_can_name_the_package_apart_from_the_binary() {
        let d = tmp("npx-pkg", &["npx"]);
        let e = &Entry {
            id: "x",
            name: "X",
            bin: "x",
            args: &["--acp"],
            npx: "autohand-cli@1.0.0 autohand",
            uvx: "",
            home: "",
            agent: "",
            env: &[],
            needs: "",
            hint: "",
        };
        let l = resolve_with(e, d.to_str().unwrap(), None).unwrap();
        assert_eq!(l.source, Source::Npx);
        assert_eq!(
            l.args,
            [
                "--yes",
                "--package=autohand-cli@1.0.0",
                script_shell(),
                "-c",
                &in_session_dir("autohand", &["--acp"], cfg!(windows))
            ]
        );
        assert_eq!(install_hint(e), "npm install -g autohand-cli");
    }

    #[test]
    fn binary_on_path_wins_over_npx() {
        let d = tmp("bin", &["gemini", "npx"]);
        let l = resolve_with(get("gemini").unwrap(), d.to_str().unwrap(), None).unwrap();
        assert_eq!(l.args, vec!["--acp".to_string()]);
        assert!(matches!(l.source, Source::Binary(_)));
    }

    #[test]
    fn npx_is_the_fallback_with_the_agent_args() {
        let d = tmp("npx", &["npx"]);
        let l = resolve_with(get("gemini").unwrap(), d.to_str().unwrap(), None).unwrap();
        assert_eq!(l.source, Source::Npx);
        let spec = get("gemini").unwrap().npx;
        assert!(spec.starts_with("@google/gemini-cli@"), "{spec}");
        assert_eq!(
            l.args,
            [
                "--yes",
                &format!("--package={spec}"),
                script_shell(),
                "-c",
                &in_session_dir("gemini", &["--acp"], cfg!(windows))
            ]
        );
    }

    #[test]
    fn npx_goes_to_the_session_folder_before_it_starts_the_agent() {
        assert_eq!(
            in_session_dir("droid", &["exec", "acp daemon"], false),
            "cd \"$OVERSEER_SESSION_DIR\" && unset npm_config_call npm_config_package npm_config_script_shell && exec droid exec 'acp daemon'"
        );
        assert_eq!(
            in_session_dir("droid", &["exec", "acp daemon"], true),
            "cd /d \"%OVERSEER_SESSION_DIR%\" && (set \"npm_config_call=\" & set \"npm_config_package=\" & set \"npm_config_script_shell=\" & set \"NoDefaultCurrentDirectoryInExePath=1\" & \"droid\" \"exec\" \"acp daemon\")"
        );
        for e in CATALOG.iter().filter(|e| !e.npx.is_empty()) {
            for w in e.npx.split(' ').chain(e.args.iter().copied()) {
                assert!(!w.contains(['"', '%', '\'']), "{}: {w}", e.id);
            }
        }
    }

    #[test]
    fn a_package_whose_command_has_another_name_says_which_one_to_run() {
        let d = tmp("npx-bin", &["npx"]);
        for (id, bin) in [
            ("autohand", "autohand"),
            ("codebuddy-code", "codebuddy"),
            ("kimi-code", "kimi"),
            ("minimax-code", "code-acp"),
        ] {
            let e = get(id).unwrap_or_else(|| panic!("{id}"));
            let l = resolve_with(e, d.to_str().unwrap(), None).unwrap();
            assert_eq!(l.args[4], in_session_dir(bin, e.args, cfg!(windows)));
        }
    }

    #[test]
    fn uvx_is_used_when_only_it_exists() {
        let d = tmp("uvx", &["uvx"]);
        let l = resolve_with(get("fast-agent").unwrap(), d.to_str().unwrap(), None).unwrap();
        assert_eq!(l.source, Source::Uvx);
        assert_eq!(l.args, vec!["fast-agent-acp", "-x"]);
    }

    #[test]
    fn nothing_found_is_none() {
        let d = tmp("none", &[]);
        assert!(resolve_with(get("goose").unwrap(), d.to_str().unwrap(), None).is_none());
        assert!(resolve_with(get("gemini").unwrap(), d.to_str().unwrap(), None).is_none());
    }

    #[test]
    fn override_wins_and_splits_words() {
        let l = resolve_with(
            get("goose").unwrap(),
            "",
            Some("/opt/x/goose-dev acp --flag"),
        )
        .unwrap();
        assert_eq!(l.program, "/opt/x/goose-dev");
        assert_eq!(l.args, vec!["acp", "--flag"]);
        assert_eq!(l.source, Source::Override);
        assert!(resolve_with(get("goose").unwrap(), "", Some("  ")).is_none());
    }

    #[test]
    fn env_key_is_shouty() {
        assert_eq!(env_key("kimi-code"), "OVERSEER_ACP_KIMI_CODE");
    }

    #[test]
    fn hints_name_the_package() {
        assert_eq!(
            install_hint(get("gemini").unwrap()),
            "npm install -g @google/gemini-cli"
        );
        assert_eq!(
            install_hint(get("fast-agent").unwrap()),
            "uv tool install fast-agent-acp"
        );
        assert!(install_hint(get("goose").unwrap()).starts_with("see https://"));
    }

    #[test]
    fn list_has_a_row_per_entry() {
        let v = list_json();
        assert_eq!(v.as_array().unwrap().len(), CATALOG.len());
        assert_eq!(v[0]["id"], "amp");
    }

    #[test]
    fn third_party_adapters_launch_from_the_official_registries() {
        let p = tmp("third", &["npx", "uvx"]);
        let path = p.to_string_lossy();
        let npx = |id| resolve_with(get(id).unwrap(), &path, None).unwrap();
        assert!(npx("amp").args[1].starts_with("--package=amp-acp@"));
        assert!(npx("autohand").args[1].starts_with("--package=autohand-cli@"));
        assert_eq!(npx("crow-cli").args, ["crow-cli", "acp"]);
        assert_eq!(npx("crow-cli").source, Source::Uvx);
        assert!(resolve_with(get("vtcode").unwrap(), &path, None).is_none());
    }

    #[test]
    fn entries_with_extra_requirements_say_so() {
        assert_eq!(get("vtcode").unwrap().env, &[("VT_ACP_ENABLED", "1")]);
        assert_eq!(get("pi-acp").unwrap().needs, "pi");
        assert!(install_hint(get("pi-acp").unwrap()).contains("@earendil-works/pi-coding-agent"));
        assert!(install_hint(get("amp").unwrap()).contains("amp login"));
        let e = get("pi-acp").unwrap();
        let without = tmp("needs-no", &["npx", "pi-acp"]);
        assert!(resolve_with(e, &without.to_string_lossy(), None).is_none());
        let with = tmp("needs-yes", &["pi", "pi-acp"]);
        assert!(resolve_with(e, &with.to_string_lossy(), None).is_some());
        assert!(resolve_with(e, &without.to_string_lossy(), Some("my-pi-acp")).is_some());
    }
}
