//! Which kind of app a name belongs to, by its domain. A short neutral table of well-known

const APPS: [(&str, &[&str]); 9] = [
    ("Video", &["youtube.com", "googlevideo.com", "ytimg.com", "netflix.com", "nflxvideo.net", "twitch.tv", "ttvnw.net", "vimeo.com", "disneyplus.com", "primevideo.com", "tiktokcdn.com", "tiktok.com"]),
    ("Music", &["spotify.com", "scdn.co", "soundcloud.com", "deezer.com", "music.apple.com", "tidal.com"]),
    ("Social", &["facebook.com", "fbcdn.net", "instagram.com", "twitter.com", "x.com", "twimg.com", "reddit.com", "redd.it", "linkedin.com", "pinterest.com"]),
    ("Messaging", &["whatsapp.net", "whatsapp.com", "telegram.org", "signal.org", "discord.com", "discordapp.com", "slack.com", "zoom.us"]),
    ("AI", &["openai.com", "chatgpt.com", "anthropic.com", "claude.ai", "gemini.google.com", "perplexity.ai", "mistral.ai"]),
    ("Development", &["github.com", "githubusercontent.com", "gitlab.com", "docker.com", "docker.io", "npmjs.org", "crates.io", "pypi.org", "stackoverflow.com"]),
    ("Games", &["steampowered.com", "steamcontent.com", "epicgames.com", "playstation.net", "xboxlive.com", "nintendo.net", "riotgames.com"]),
    ("Cloud", &["icloud.com", "apple.com", "dropbox.com", "drive.google.com", "onedrive.com", "amazonaws.com", "cloudfront.net", "windowsupdate.com"]),
    ("Shopping", &["amazon.com", "ebay.com", "aliexpress.com", "etsy.com"]),
];

/// The longest suffix that fits decides.
pub fn category(domain: &str) -> &'static str {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    APPS.iter()
        .flat_map(|(name, list)| list.iter().map(move |s| (*name, *s)))
        .filter(|(_, s)| domain.strip_suffix(s).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
        .max_by_key(|(_, s)| s.len())
        .map_or("Other", |(name, _)| name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_domain_has_one_kind() {
        use super::category;
        assert_eq!(category("rr1.googlevideo.com"), "Video");
        assert_eq!(category("music.apple.com"), "Music");
        assert_eq!(category("apple.com"), "Cloud");
        assert_eq!(category("notapple.com"), "Other");
    }
}
