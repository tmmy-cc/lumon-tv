//! The command line of the shell.

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub struct Options {
    pub url: String,
    /// A mode name (`1080p60hz`) or `WIDTHxHEIGHT[@HZ]`; None keeps the mode of the display.
    pub mode: Option<String>,
    /// A transparent page background, so that a plane below the page shows through it.
    pub alpha: bool,
    pub card: String,
    /// Offers the glass protocol to the page: panels the page reports get glass drawn under the page.
    pub glass: bool,
    /// The glass shows a procedural test picture where the video would be.
    pub glass_test: bool,
    /// Hands `/dev/vframe_dmabuf` descriptors to the web process over a Unix socket (`LUMON_VIDEO_SOCKET`)
    /// so WebKit renders `backdrop-filter: lumon-glass()` over the video layer natively.
    pub video_backdrop: bool,
}

pub const USAGE: &str = "usage: lumon-shell --url <url> [--mode 1080p60hz | --mode 1920x1080@60] [--alpha] [--glass | --glass-test] [--video-backdrop] [--card /dev/dri/card0]";

/// Reads the arguments after the program name. The page may also be given without `--url`.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options { url: String::new(), mode: None, alpha: false, card: "/dev/dri/card0".to_string(), glass: false, glass_test: false, video_backdrop: false };
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).filter(|v| !v.starts_with("--")).cloned().ok_or_else(|| format!("{} needs a value", args[i]));
        match args[i].as_str() {
            "--url" => {
                options.url = value(i)?;
                i += 1;
            }
            "--mode" => {
                options.mode = Some(value(i)?);
                i += 1;
            }
            "--card" => {
                options.card = value(i)?;
                i += 1;
            }
            "--alpha" => options.alpha = true,
            "--glass" => options.glass = true,
            "--glass-test" => {
                options.glass = true;
                options.glass_test = true;
            }
            "--video-backdrop" => options.video_backdrop = true,
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            url if options.url.is_empty() => options.url = url.to_string(),
            extra => return Err(format!("unexpected argument {extra}")),
        }
        i += 1;
    }
    if options.url.is_empty() {
        return Err("no page given".to_string());
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_page_mode_and_alpha_are_read_in_any_order() {
        let o = parse(&args("--alpha --mode 2160p60hz --url http://127.0.0.1:8099/index.html?video=1")).unwrap();
        assert_eq!(o, Options { url: "http://127.0.0.1:8099/index.html?video=1".into(), mode: Some("2160p60hz".into()), alpha: true, card: "/dev/dri/card0".into(), glass: false, glass_test: false, video_backdrop: false });
        assert!(parse(&args("--glass --alpha http://x/")).unwrap().glass);
        assert!(parse(&args("--video-backdrop --alpha http://x/")).unwrap().video_backdrop);
        let t = parse(&args("--glass-test http://x/")).unwrap();
        assert!(t.glass && t.glass_test);
        let o = parse(&args("http://x/ --card /dev/dri/card1")).unwrap();
        assert_eq!((o.url.as_str(), o.mode, o.alpha, o.card.as_str()), ("http://x/", None, false, "/dev/dri/card1"));
    }

    #[test]
    fn a_missing_page_or_value_and_unknown_options_are_errors() {
        assert_eq!(parse(&args("--alpha")), Err("no page given".into()));
        assert_eq!(parse(&args("--url")), Err("--url needs a value".into()));
        assert_eq!(parse(&args("--mode --alpha --url http://x/")), Err("--mode needs a value".into()));
        assert_eq!(parse(&args("--fast http://x/")), Err("unknown option --fast".into()));
        assert_eq!(parse(&args("http://x/ http://y/")), Err("unexpected argument http://y/".into()));
    }
}
