/// Canonical operation registry extracted from the Node.js hub.
///
/// Registration does not imply that a native Rust handler exists yet.
pub const ALL: &[&str] = &[
    "jog.turn",
    "jog.mid",
    "prompter.clip",
    "slate.send",
    "key.press",
    "key.app",
    "audio.vol",
    "audio.mute",
    "audio.app",
    "audio.appmute",
    "audio.default",
    "audio.balance",
    "audio.panic",
    "audio.ptt",
    "media.cmd",
    "media.seek",
    "media.pick",
    "input.move",
    "input.scroll",
    "input.click",
    "input.key",
    "input.text",
    "console.press",
    "kv.set",
    "proc.kill",
    "app.open",
    "game.play",
    "clip.pick",
    "docker.do",
    "rules.pause",
    "bright.set",
    "plans.set",
    "aprof.save",
    "aprof.del",
    "aprof.go",
    "modes.set",
    "modes.keep",
    "modes.multi",
    "services.set",
    "sleep.set",
    "duck.set",
    "listen.set",
    "player.stop",
    "inbox.clear",
    "link.open",
    "spotify.play",
    "spotify.like",
    "ha.toggle",
    "ha.say",
    "obs.live",
    "obs.rec",
    "obs.pause",
    "obs.replay",
    "obs.save",
    "obs.vcam",
    "obs.vcamoff",
    "obs.scene",
    "obs.item",
    "obs.trans",
    "obs.vol",
    "obs.mute",
    "video.notes",
    "video.save",
    "video.send",
    "video.frame",
    "video.show",
    "drop.check",
    "drop.text",
    "drop.open",
    "drop.show",
    "drop.folder",
    "screen.tap",
    "scene.go",
    "scene.undo",
    "scene.save",
    "scene.over",
    "scene.del",
    "win.put",
    "win.do",
    "win.undo",
];

pub fn contains(operation: &str) -> bool {
    ALL.contains(&operation)
}

pub fn count() -> usize {
    ALL.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_contains_all_80_node_operations() {
        assert_eq!(count(), 80);

        let unique: HashSet<&str> = ALL.iter().copied().collect();
        assert_eq!(unique.len(), 80);
    }

    #[test]
    fn registry_rejects_unknown_operations() {
        assert!(contains("kv.set"));
        assert!(contains("audio.vol"));
        assert!(contains("obs.scene"));
        assert!(contains("win.put"));

        assert!(!contains("kv.delete"));
        assert!(!contains("system.shell"));
        assert!(!contains("key.constructor"));
    }
}
