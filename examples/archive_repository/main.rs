use createos::{ArchiveSource, Client, CreateSandboxRequest, ExecOptions, RunCommandRequest};

#[tokio::main]
async fn main() -> createos::Result<()> {
    let client = Client::from_env()?;
    let sandbox = client
        .create_sandbox(CreateSandboxRequest {
            shape: "s-1vcpu-1gb".into(),
            rootfs: Some("devbox:1".into()),
            timeout_minutes: Some(10),
            source: Some(
                ArchiveSource {
                    url: std::env::var("ARCHIVE_URL").unwrap_or_default(),
                    strip_components: 1,
                }
                .into(),
            ),
            ..Default::default()
        })
        .await?;
    let result = sandbox
        .run_command(
            RunCommandRequest {
                command: "pwd".into(),
                ..Default::default()
            },
            ExecOptions::default(),
        )
        .await;
    let cleanup = sandbox.destroy().await;
    let result = result?;
    cleanup?;
    if result.result.exit_code != 0 || !result.result.error_message.is_empty() {
        return Err(createos::Error::InvalidArgument(
            "archive inspection failed".into(),
        ));
    }
    println!("Archive extracted into /workspace/repo");
    Ok(())
}
