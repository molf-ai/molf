//! Claude Code's own shell count, below its prompt, never from reply text.

use molf_session::Session;

pub fn read(session: &Session) -> u16 {
    let bar = session.scrollbar();
    let size = session.size();
    let (Some(last), Some(right)) = (bar.total.checked_sub(1), size.cols.checked_sub(1)) else { return 0 };
    // An early prompt can be near the top with empty rows below it. Read
    // the live viewport, never scrollback or the client's scrolled view.
    let first = bar.total.saturating_sub(u64::from(size.rows));
    let text = session.read_text((first, 0), (last, right)).unwrap_or_default();
    screen(&text)
}

fn screen(text: &str) -> u16 {
    let lines: Vec<_> = text.lines().map(str::trim).collect();
    let Some(prompt) = lines.iter().rposition(|line| line.starts_with('❯')) else { return 0 };
    // Claude's lower input border separates anything the person is typing
    // from the footer. A quoted shell count in a reply or draft is no signal.
    let Some(border) =
        lines.iter().enumerate().skip(prompt + 1).find_map(|(i, line)| {
            (line.chars().count() >= 3 && line.chars().all(|c| c == '─' || c == '━')).then_some(i)
        })
    else {
        return 0;
    };
    lines[border + 1..].iter().take(4).find_map(|line| footer(line)).unwrap_or(0)
}

fn footer(line: &str) -> Option<u16> {
    for part in line.split(['·', ',', '│']) {
        let part = part.trim();
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || !part[digits..].starts_with(char::is_whitespace) {
            continue;
        }
        let tail = part[digits..].trim();
        let tail = tail.strip_prefix("active ").unwrap_or(tail);
        let rest = tail.strip_prefix("shells").or_else(|| tail.strip_prefix("shell"));
        let Some(rest) = rest else { continue };
        let rest = rest.trim();
        if rest.is_empty() || rest == "still running" || rest == "(↓ to manage)" || rest == "(↓ manage)" {
            return part[..digits].parse::<u64>().ok().map(|n| n.min(u64::from(u16::MAX)) as u16);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_variants_count_only_shells() {
        for (text, count) in [
            ("0 shells still running", Some(0)),
            ("1 shell still running", Some(1)),
            ("3 shells still running", Some(3)),
            ("· 2 shells · ↓ to manage", Some(2)),
            ("bypass permissions on · 1 shell · ↓ manage", Some(1)),
            ("2 shells (↓ manage)", Some(2)),
            ("2 shells, 1 monitor · ↓ to manage", Some(2)),
            ("1 active shell", Some(1)),
            ("3 active shells", Some(3)),
            ("65536 shells", Some(u16::MAX)),
            ("? for shortcuts", None),
            ("2 background tasks", None),
            ("1 MCP task · 2 monitors", None),
            ("I left 2 shells still running", None),
            ("2 shells stopped", None),
            ("2 shellscripts", None),
            ("-2 shells", None),
        ] {
            assert_eq!(footer(text), count, "{text}");
        }
    }

    #[test]
    fn only_the_live_footer_below_the_prompt_counts() {
        assert_eq!(screen("2 shells still running\n────\n❯\n────\n? for shortcuts"), 0);
        assert_eq!(screen("❯ 2 shells still running\n────\n? for shortcuts"), 0);
        assert_eq!(screen("❯\n────\n· 2 shells · ↓ to manage"), 2);
        assert_eq!(screen("❯\n────\n1 shell\n\n\n"), 1);
        assert_eq!(screen("❯\n────\n0 shells still running"), 0);
        assert_eq!(screen("❯\n────\n? for shortcuts"), 0);
        assert_eq!(screen("2 shells still running"), 0);
    }
}
