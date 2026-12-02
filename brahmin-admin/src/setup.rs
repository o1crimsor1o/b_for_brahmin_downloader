use std::{future::Future, time::Duration};

use anyhow::{Context, Result};
use brahmin_core::share_settings::ShareAccess;

use crate::drive::CliBackend;

pub const LABELS: [&str; 3] = ["Proton Drive CLI", "Account access", "Viewer link"];

pub enum Check {
    Passed(&'static str),
    Failed(&'static str, anyhow::Error),
    Skipped,
}

pub async fn run(path: &str, access: &ShareAccess) -> [Check; 3] {
    if let Err(error) = bounded(CliBackend::check_cli()).await {
        return [
            Check::Failed("Install proton-drive and put it on PATH", error),
            Check::Skipped,
            Check::Skipped,
        ];
    }
    let cli = Check::Passed("Available");
    if let Err(error) = bounded(CliBackend::check_account()).await {
        return [
            cli,
            Check::Failed(
                "Check sign-in (proton-drive auth login) and connectivity",
                error,
            ),
            Check::Skipped,
        ];
    }
    let account = Check::Passed("Signed in and able to read My files");
    let folder = bounded(async {
        access.validate("Open Settings.")?;
        crate::drive_path(path)?;
        CliBackend::new(access.password())
            .verify_publish_destination(path, &access.link)
            .await?;
        Ok(())
    })
    .await;
    let destination = match folder {
        Ok(()) => Check::Passed("Matches the public Drive folder"),
        Err(error) => Check::Failed("Check the folder, Viewer link and password", error),
    };
    [cli, account, destination]
}

async fn bounded(check: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(20), check)
        .await
        .context("The Proton Drive check timed out")?
}
