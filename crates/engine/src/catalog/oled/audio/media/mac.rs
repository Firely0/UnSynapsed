use super::*;

pub(super) struct Player;
impl Player {
    pub(super) fn playing(&mut self) -> Result<String> {
        // Literal script, no shell or data interpolation. Only query Music
        // when it is already running and the user has enabled track titles.
        const QUERY: &str = r#"
if application id "com.apple.Music" is running then
    tell application id "com.apple.Music"
        if player state is playing then
            set t to current track
            return (name of t as text) & (character id 31) & (artist of t as text)
        end if
    end tell
end if
return ""
"#;
        let result = unsynapsed_base::launcher::child_command("/usr/bin/osascript")
            .args(["-e", QUERY])
            .output()?;
        anyhow::ensure!(
            result.status.success(),
            "Allow UnSynapsed to read Music in Privacy & Security → Automation."
        );
        let text = String::from_utf8_lossy(&result.stdout);
        let (title, artist) = text.split_once('\u{1f}').unwrap_or((&text, ""));
        Ok(track(title, artist))
    }
}
