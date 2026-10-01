use molf_settings::values::GhosttyTheme;

const OWNERS_BLOCK: &str = "background = #1d262a
cursor-color = #eaeaea
cursor-text = #000000
foreground = #e7ebed
palette = 0=#435b67
palette = 1=#fc3841
palette = 2=#5cf19e
palette = 3=#fed032
palette = 4=#37b6ff
palette = 5=#fc226e
palette = 6=#59ffd1
palette = 7=#ffffff
palette = 8=#a1b0b8
palette = 9=#fc746d
palette = 10=#adf7be
palette = 11=#fee16c
palette = 12=#70cfff
palette = 13=#fc669b
palette = 14=#9affe6
palette = 15=#ffffff
selection-background = #4e6a78
selection-foreground = #e7ebed
theme = Material Design Colors
";

#[test]
fn a_ghostty_block_parses_whole_and_skips_what_is_not_a_colour() {
    let theme = GhosttyTheme::parse(OWNERS_BLOCK).unwrap();
    assert_eq!((theme.background, theme.foreground), (0x1d262a, 0xe7ebed));
    assert_eq!((theme.cursor, theme.cursor_text), (Some(0xeaeaea), Some(0x000000)));
    assert_eq!((theme.selection_background, theme.selection_foreground), (Some(0x4e6a78), Some(0xe7ebed)));
    assert_eq!(theme.palette[0], Some(0x435b67));
    assert_eq!(theme.palette[12], Some(0x70cfff));
    assert!(theme.palette.iter().all(Option::is_some));
}

#[test]
fn a_partial_palette_leaves_the_rest_to_the_mode() {
    let theme = GhosttyTheme::parse("background = 101010\nforeground = #eeeeee\npalette = 3=#fed032\npalette = 200=#000000").unwrap();
    assert_eq!(theme.palette[3], Some(0xfed032));
    assert_eq!(theme.palette.iter().filter(|c| c.is_some()).count(), 1);
}

#[test]
fn a_bad_colour_or_a_missing_background_rejects_the_theme() {
    assert!(GhosttyTheme::parse("background = #1d262\nforeground = #ffffff").unwrap_err().contains("line 1"));
    assert!(GhosttyTheme::parse("foreground = #ffffff").is_err());
    assert!(GhosttyTheme::parse("background = #000000\nforeground = #ffffff\npalette = x").unwrap_err().contains("line 3"));
}

#[test]
fn comments_blank_lines_and_other_keys_are_skipped() {
    let theme = GhosttyTheme::parse("# mine\n\nfont-size = 14\nbackground=#000000\nforeground=#ffffff\nkeybind = ctrl+a=new_tab").unwrap();
    assert_eq!((theme.background, theme.foreground), (0, 0xffffff));
}
