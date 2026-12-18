use createos::{Client, CreateSandboxRequest, ExecOptions, RequestOptions, RunCommandRequest};
use std::{env, time::Duration};

const CLONE_SCRIPT: &str = r#"set -eu
umask 077
IFS= read -r GIT_ACCESS_TOKEN
export GIT_ACCESS_TOKEN
helper=$(mktemp)
trap 'rm -f "$helper"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
cat > "$helper" <<'ASKPASS'
#!/bin/sh
case "$1" in
  *Username*) printf '%s\n' 'x-access-token' ;;
  *Password*) printf '%s\n' "$GIT_ACCESS_TOKEN" ;;
  *) exit 1 ;;
esac
ASKPASS
chmod 700 "$helper"
export GIT_ASKPASS="$helper" GIT_TERMINAL_PROMPT=0
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null LC_ALL=C
mkdir -p "$(dirname "$2")"
git -c credential.helper= -c http.followRedirects=false clone --depth=1 -- "$1" "$2"
unset GIT_ACCESS_TOKEN
"#;

fn repository_url(value: &str) -> Result<String, &'static str> {
    let parsed = url::Url::parse(value).map_err(|_| "invalid repository URL")?;
    let path: Vec<_> = value
        .strip_prefix("https://github.com/")
        .ok_or("repository must use GitHub HTTPS")?
        .split('/')
        .collect();
    if parsed.host_str() != Some("github.com")
        || path.len() != 2
        || path[0].starts_with('.')
        || path.iter().any(|part| {
            matches!(*part, "" | "." | "..")
                || !part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
    {
        return Err("invalid repository URL");
    }
    let name = path[1].strip_suffix(".git").unwrap_or(path[1]);
    if matches!(name, "" | "." | "..") {
        return Err("invalid repository name");
    }
    // This is a case-sensitive GitHub URL suffix, not a local file extension.
    #[allow(clippy::case_sensitive_file_extension_comparisons)]
    let clone_url = if value.ends_with(".git") {
        value.to_owned()
    } else {
        format!("{value}.git")
    };
    Ok(clone_url)
}

fn options() -> ExecOptions {
    ExecOptions {
        request: RequestOptions {
            timeout: Some(Duration::from_secs(180)),
            disable_retry: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    let repo = repository_url(&env::var("GIT_REPO_URL").unwrap_or_default())?;
    let token = env::var("GIT_ACCESS_TOKEN").map_err(|_| "set GIT_ACCESS_TOKEN")?;
    if token.is_empty() || token.contains(['\r', '\n']) {
        return Err("GIT_ACCESS_TOKEN must be a single-line token");
    }
    let client = Client::from_env().map_err(|_| "CreateOS configuration failed")?;
    if client.base_url().scheme() != "https" {
        return Err("this example requires an HTTPS CreateOS API URL");
    }
    let sandbox = client
        .create_sandbox(CreateSandboxRequest {
            shape: "s-1vcpu-1gb".into(),
            rootfs: Some("devbox:1".into()),
            timeout_minutes: Some(10),
            ..Default::default()
        })
        .await
        .map_err(|_| "sandbox creation failed")?;
    let outcome = async {
        let setup = sandbox.run_command(RunCommandRequest {
            command: "sh".into(), arguments: vec!["-c".into(), "command -v git >/dev/null || (apt-get update -qq && apt-get install -y --no-install-recommends git ca-certificates -qq)".into()], ..Default::default()
        }, options()).await.map_err(|_| "Git prerequisite setup failed")?;
        if setup.result.exit_code != 0 || !setup.result.error_message.is_empty() { return Err("Git prerequisite setup failed"); }
        let cloned = sandbox.run_command(RunCommandRequest {
            command: "sh".into(), arguments: vec!["-c".into(), CLONE_SCRIPT.into(), "private-git-clone".into(), repo, "/workspace/repo".into()],
            standard_input: Some(format!("{token}\n")), ..Default::default()
        }, options()).await.map_err(|_| "private clone failed; check credentials and repository access")?;
        if cloned.result.exit_code != 0 || !cloned.result.error_message.is_empty() { return Err("private clone failed; check credentials and repository access"); }
        println!("Private repository cloned into /workspace/repo");
        // Run build or analysis commands here without passing the token.
        Ok(())
    }.await;
    let cleanup = sandbox
        .destroy()
        .await
        .map_err(|_| "sandbox cleanup failed");
    outcome?;
    cleanup
}

#[cfg(test)]
mod tests {
    use super::repository_url;

    #[test]
    fn accepts_dot_prefixed_repositories() {
        assert_eq!(
            repository_url("https://github.com/team/.github-private"),
            Ok("https://github.com/team/.github-private.git".to_string())
        );
    }

    #[test]
    fn rejects_unsafe_repository_paths() {
        for value in [
            "https://github.com/team/..",
            "https://github.com/team/..git",
            "https://github.com/team/...git",
            "https://github.com/team/.git",
            "https://user:password@github.com/team/repo",
            "https://github.com.evil.test/team/repo",
            "https://github.com/team/repo?token=value",
            "https://github.com/team/repo\n",
        ] {
            assert!(repository_url(value).is_err(), "accepted {value}");
        }
    }
}
