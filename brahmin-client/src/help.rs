//! Help shared by the pack installer and the command line.

pub const PACK: &[(&str, &str)] = &[
    (
        "Choose your game",
        "Close Fallout 76. Choose Steam or Xbox / Game Pass. If neither appears, pick the folder that contains your Fallout 76 game. Check the suggested Documents folder too.",
    ),
    (
        "Check before installing",
        "Choose Check Current Pack. The installer shows what needs downloading, what an update will remove, and any files that are in the way. Use Install Current Pack or Update Pack when you are ready.",
    ),
    (
        "Choose optional mods",
        "After checking the pack, open Optional NSFW mods if the pack offers adult content. New choices stay off until you turn them on. Check the pack again after changing your choices.",
    ),
    (
        "Keep your own files",
        "If an existing file is in the way, move it somewhere safe and check again. If the installer offers a new copy of settings you edited, choose Keep My Edits or Replace and Back Up.",
    ),
    (
        "Finish setup and play",
        "After installing, use Preview Config Changes to review and save the game's settings. Use Copy Ready-to-Paste Config if you prefer to make the changes yourself. Choose Check My Config before playing.",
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
