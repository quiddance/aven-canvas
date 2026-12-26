use canvas_engine::provider::{link, player};

#[test]
fn normalize_paste_then_require_the_exact_stored_source() {
    for (input, kind, canonical, embed, height) in [
        (
            " https://youtu.be/abcdefghijk?si=x ",
            "youtube",
            "https://www.youtube.com/watch?v=abcdefghijk",
            "https://www.youtube.com/embed/abcdefghijk",
            275,
        ),
        (
            "https://music.youtube.com/playlist?list=PL_1&feature=share",
            "music",
            "https://music.youtube.com/playlist?list=PL_1",
            "https://www.youtube.com/embed/videoseries?list=PL_1",
            275,
        ),
        (
            "https://open.spotify.com/intl-fr/track/0123456789012345678901?si=x",
            "spotify",
            "https://open.spotify.com/track/0123456789012345678901",
            "https://open.spotify.com/embed/track/0123456789012345678901",
            184,
        ),
        (
            "https://music.apple.com/gb/album/café-mix/123?i=42&at=x",
            "apple",
            "https://music.apple.com/gb/album/caf%C3%A9-mix/123?i=42",
            "https://embed.music.apple.com/gb/album/caf%C3%A9-mix/123?i=42",
            223,
        ),
    ] {
        let descriptor = link(input).unwrap();
        assert_eq!(descriptor.source, canonical);
        assert_eq!(descriptor.kind, kind);
        assert_eq!(descriptor.height, height);
        assert_eq!(player(kind, canonical).unwrap().url, embed);
        assert!(player(kind, input).is_none());
        assert!(player("page", canonical).is_none());
    }
}

#[test]
fn apple_requires_two_letters_and_at_most_one_title_segment() {
    for path in [
        "u1/album/123",
        "12/album/123",
        "u_/album/123",
        "us/album/a/b/123",
        "us/album/a%2Fb/123",
        "us/album/../123",
        "us/song/..",
        "us/SONG/123",
    ] {
        let source = format!("https://music.apple.com/{path}");
        assert!(link(&source).is_none(), "{path}");
        assert!(player("apple", &source).is_none());
    }
    for path in [
        "US/song/123",
        "us/playlist/pl.abc-123",
        "fr/music-video/a%20b/1",
        "de/album/example/123",
    ] {
        let source = format!("https://music.apple.com/{path}");
        assert_eq!(
            player("apple", &source).unwrap().url,
            format!("https://embed.music.apple.com/{path}")
        );
    }
}

#[test]
fn only_known_https_destinations_and_bounded_identifiers() {
    for input in [
        "https://user@music.apple.com/us/song/1",
        "https://www.youtube.com:443/watch?v=abcdefghijk",
        "https://open.spotify.com.example/track/0123456789012345678901",
        "http://youtu.be/abcdefghijk",
        "https://music.youtube.com/watch?v=%2Fabcdefghij",
        "https://open.spotify.com/track/abc",
        "https://www.youtube.com/watch?v=abcdefghij!",
    ] {
        assert!(link(input).is_none(), "{input}");
    }
    assert!(
        link(&format!(
            "https://music.apple.com/us/album/{}/123",
            "é".repeat(1200)
        ))
        .is_none()
    );
}
