use createos::{Client, CreateSandboxRequest, Error, ExecOptions, GitSource, RunCommandRequest};
use std::env;

#[tokio::main]
async fn main() -> createos::Result<()> {
    let client = Client::from_env()?;
    let sandbox = client
        .create_sandbox(CreateSandboxRequest {
            shape: "s-1vcpu-1gb".into(),
            rootfs: Some("devbox:1".into()),
            timeout_minutes: Some(10),
            source: Some(
                GitSource {
                    url: env::var("GIT_REPO_URL").unwrap_or_default(),
                    username: Some("x-access-token".into()),
                    password: Some(env::var("GIT_ACCESS_TOKEN").unwrap_or_default()),
                    depth: Some(1),
                    revision: env::var("GIT_REVISION").ok(),
                    ..Default::default()
                }
                .into(),
            ),
            ..Default::default()
        })
        .await?;
    println!("created: {}", sandbox.id());
    let result = async {
        let location = sandbox
            .run_command(
                RunCommandRequest {
                    command: "pwd".into(),
                    ..Default::default()
                },
                ExecOptions {
                    cwd: Some("/tmp".into()),
                    ..Default::default()
                },
            )
            .await?;
        if location.result.exit_code != 0
            || !location.result.error_message.is_empty()
            || location.result.standard_output.trim() != "/tmp"
        {
            return Err(Error::InvalidArgument(
                "working directory override failed".into(),
            ));
        }
        sandbox
            .run_command(
                RunCommandRequest {
                    command: "git".into(),
                    arguments: vec!["status".into(), "--short".into()],
                    ..Default::default()
                },
                ExecOptions::default(),
            )
            .await
    }
    .await;
    // Always run cleanup, including when inspection failed.
    let cleanup = sandbox.destroy().await;
    let result = result?;
    if result.result.exit_code != 0 || !result.result.error_message.is_empty() {
        return Err(Error::InvalidArgument(
            "repository inspection failed".into(),
        ));
    }
    cleanup?;
    println!("Private repository cloned into /workspace/repo");
    Ok(())
}
