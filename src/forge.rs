use std::path::PathBuf;
use std::process::Command;

pub struct Cli {
    default: &'static str,
    host_env: &'static [&'static str],
    config: fn() -> Vec<PathBuf>,
    under: Option<&'static str>,
    tokens: &'static [&'static str],
    token_is_default: bool,
    foreign: &'static [&'static str],
}

const GITLAB_TOKENS: &[&str] = &["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

pub const GH: Cli = Cli {
    default: "github.com",
    host_env: &["GH_HOST"],
    config: || files("GH_CONFIG_DIR", &["gh", "GitHub CLI"], "hosts.yml"),
    under: None,
    tokens: &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"],
    token_is_default: false,
    foreign: GITLAB_TOKENS,
};

pub const GLAB: Cli = Cli {
    default: "gitlab.com",
    host_env: &["GITLAB_HOST", "GITLAB_URI", "GL_HOST"],
    config: || files("GLAB_CONFIG_DIR", &["glab-cli"], "config.yml"),
    under: Some("hosts"),
    tokens: GITLAB_TOKENS,
    token_is_default: true,
    foreign: &[
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ],
};

fn files(var: &str, names: &[&str], file: &str) -> Vec<PathBuf> {
    let dir = |v: &str| {
        std::env::var_os(v)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
    };
    if let Some(d) = dir(var) {
        return vec![d.join(file)];
    }
    let home = crate::home();
    [
        dir("XDG_CONFIG_HOME"),
        Some(home.join(".config")),
        Some(home.join("Library/Application Support")),
        dir("APPDATA"),
        dir("LOCALAPPDATA"),
    ]
    .into_iter()
    .flatten()
    .flat_map(|d| names.iter().map(move |n| d.join(n).join(file)))
    .collect()
}

fn bare(host: &str) -> String {
    let h = host.split_once("://").map_or(host, |(_, r)| r);
    let h = h.split(['/', ':']).next().unwrap_or("");
    h.trim().to_ascii_lowercase()
}

fn hosts(yaml: &str, under: Option<&str>) -> Vec<String> {
    let mut inside = under.is_none();
    let mut level: Option<usize> = under.is_none().then_some(0);
    let mut out = vec![];
    for l in yaml.lines() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let at = l.len() - l.trim_start().len();
        if let Some(name) = under.filter(|_| at == 0) {
            inside = t.strip_suffix(':') == Some(name);
            level = None;
            continue;
        }
        if inside && at == *level.get_or_insert(at) {
            if let Some(k) = t.strip_suffix(':') {
                out.push(bare(k.trim_matches(['"', '\''])));
            }
        }
    }
    out
}

fn chosen(yaml: &str) -> Option<String> {
    yaml.lines()
        .find_map(|l| l.strip_prefix("host:"))
        .map(|v| bare(v.trim().trim_matches(['"', '\''])))
        .filter(|h| !h.is_empty())
}

fn user_of(yaml: &str, host: &str) -> Option<String> {
    let mut inside = false;
    yaml.lines()
        .filter(|l| !l.trim().is_empty())
        .find_map(|l| {
            if !l.starts_with(char::is_whitespace) {
                inside = l
                    .trim()
                    .strip_suffix(':')
                    .is_some_and(|k| bare(k.trim_matches(['"', '\''])) == host);
                return None;
            }
            l.trim().strip_prefix("user:").filter(|_| inside)
        })
        .map(|u| u.trim().trim_matches(['"', '\'']).to_string())
        .filter(|u| !u.is_empty())
}

impl Cli {
    fn named(&self) -> Option<String> {
        self.host_env
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .map(|h| bare(&h))
            .find(|h| !h.is_empty())
    }

    pub fn knows(&self, host: &str) -> bool {
        host == self.default
            || self.home() == host
            || (self.config)()
                .iter()
                .filter_map(|f| std::fs::read_to_string(f).ok())
                .any(|y| hosts(&y, self.under).iter().any(|h| h == host))
    }

    fn configured(&self) -> Option<String> {
        self.under?;
        (self.config)()
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .find_map(|y| chosen(&y))
    }

    pub fn user(&self, host: &str) -> Option<String> {
        (self.config)()
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .find_map(|y| user_of(&y, host))
    }

    pub fn home(&self) -> String {
        self.named()
            .or_else(|| self.configured())
            .unwrap_or_else(|| self.default.into())
    }

    pub fn pin(&self, cmd: &mut Command) -> String {
        cmd.env(self.host_env[0], self.default);
        self.default.into()
    }

    pub fn limit_tokens(&self, cmd: &mut Command, host: &str) {
        for k in self.foreign {
            cmd.env_remove(k);
        }
        let own = if self.token_is_default {
            self.home() == host
        } else {
            self.named().is_none_or(|n| n == host)
        };
        if !own {
            for k in self.tokens {
                cmd.env_remove(k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_read_from_both_cli_configs() {
        let gh = "github.com:\n    user: me\n    users:\n        me:\n\"ghe.acme.io\":\n    git_protocol: ssh\n";
        assert_eq!(hosts(gh, None), ["github.com", "ghe.acme.io"]);
        assert_eq!(user_of(gh, "github.com").as_deref(), Some("me"));
        assert_eq!(user_of(gh, "ghe.acme.io"), None);
        let glab = "git_protocol: ssh\nhosts:\n    # known\n    gitlab.com:\n        token: x\n    git.acme.io:8443:\n        api_protocol: https\n        user:\nother:\n    nope.io:\n";
        assert_eq!(hosts(glab, Some("hosts")), ["gitlab.com", "git.acme.io"]);
        assert_eq!(
            chosen("git_protocol: ssh\nhost: \"git.acme.io\"\nhosts:\n    host: x\n").as_deref(),
            Some("git.acme.io")
        );
        assert_eq!(chosen("host:\nhosts:\n    a.b:\n"), None);
        assert!(hosts("hosts:\n", Some("hosts")).is_empty());
        assert!(hosts("not yaml", None).is_empty());
    }

    #[test]
    fn only_the_public_host_is_known_without_a_login() {
        assert!(GH.knows("github.com") && GLAB.knows("gitlab.com"));
        assert!(!GH.knows("ghe.not-logged-in.example"));
        assert!(!GLAB.knows("gitlab.not-logged-in.example"));
        assert_eq!(bare("https://Git.acme.io:8443/api/"), "git.acme.io");
    }

    #[test]
    fn tokens_of_the_other_forge_are_not_passed_on() {
        let mut c = Command::new("gh");
        GH.limit_tokens(&mut c, "github.com");
        let gone = |k: &str| c.get_envs().any(|(n, v)| n == k && v.is_none());
        assert!(gone("GITLAB_TOKEN") && !gone("GH_TOKEN"));

        let kept = |host: &str| {
            let mut c = Command::new("glab");
            GLAB.limit_tokens(&mut c, host);
            let gone = c.get_envs().any(|(n, _)| n == "GITLAB_TOKEN");
            !gone
        };
        assert!(kept(&GLAB.home()));
        assert!(!kept("code.acme.example"));
    }
}
