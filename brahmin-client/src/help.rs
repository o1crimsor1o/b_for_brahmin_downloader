//! Help shared by the pack installer and the command line.

/// Help topics as title and text.
pub const PACK: &[(&str, &str)] = &[
    (
        "Choose your game",
        "Close Fallout 76. Choose Steam or Xbox / Game Pass. If neither appears, pick the folder that contains your Fallout 76 game. Check the suggested Documents folder too.",
    ),
    (
        "Check before installing",
        "The installer checks the latest release and shows the download and any conflicts. Choose Start when you are ready.",
    ),
    (
        "Choose optional mods",
        "After checking the pack, open Optional NSFW mods if the pack offers adult content. New choices stay off until you turn them on. The review refreshes when you change your choices.",
    ),
    (
        "Keep your own files",
        "If an existing file is in the way, move it somewhere safe and check again. If the installer offers a new copy of settings you edited, choose Keep My Edits or Replace and Back Up.",
    ),
    (
        "Finish setup and play",
        "The installer updates the archive settings and backs up your INI. Advanced contains the manual config tools.",
    ),
    (
        "Update or undo later",
        "Reopen the same installer when your pack maker sends an update. Undo Last Install reverses the last pack change. Review the game settings again afterward.",
    ),
    (
        "If the installer cannot continue",
        "Close the game, free space on the drive named in the message, and try again. If the pack is unavailable, ask the pack maker. If a message says the installer is too old, update the desktop Downloader or ask for a newer installer.",
    ),
];

/// Prints the help to standard output.
///
/// # Errors
///
/// Fails when the output cannot be written. A closed pipe, as with `| head`, is not an error.
pub fn print_pack() -> std::io::Result<()> {
    use std::io::Write;

    let mut output = std::io::stdout().lock();
    let result: std::io::Result<()> = (|| {
        writeln!(output, "Fallout 76 pack installer")?;
        for (title, text) in PACK {
            writeln!(output, "\n{title}\n{text}")?;
        }
        Ok(())
    })();
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}
