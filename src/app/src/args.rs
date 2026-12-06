//! THE ARGUMENTS: `fantastic-app [--fullscreen] [<folder> | <url>]`. Pure.

use std::ffi::OsString;
use std::path::Path;

use crate::open::Target;

/// What the app was started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// The fullscreen mode's screen: fullscreen, no decorations, no menu, no dialogs.
    pub fullscreen: bool,
    /// What to open: a folder (absolute, a relative one joined to `cwd`) or a URL.
    pub target: Option<Target>,
}

/// `argv` (without the program) read against `cwd`. `--fullscreen` is the only
/// option; any other word starting with `-` is refused. A word starting with
/// `http://` or `https://` is a URL; any other is a folder. One target at most.
pub fn parse(argv: impl IntoIterator<Item = OsString>, cwd: &Path) -> Result<Args, String> {
    let mut args = Args {
        fullscreen: false,
        target: None,
    };
    for word in argv {
        if word == "--fullscreen" {
            args.fullscreen = true;
            continue;
        }
        let bytes = word.as_encoded_bytes();
        if bytes.starts_with(b"-") {
            return Err(format!("unknown option {}", word.to_string_lossy()));
        }
        let target = if bytes.starts_with(b"http://") || bytes.starts_with(b"https://") {
            match word.into_string() {
                Ok(url) => Target::Url(url),
                Err(w) => return Err(format!("{} is not a UTF-8 URL", w.to_string_lossy())),
            }
        } else {
            Target::Folder(cwd.join(word))
        };
        if args.target.is_some() {
            return Err("one folder or URL at most".into());
        }
        args.target = Some(target);
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parse_words(words: &[&str], cwd: &Path) -> Result<Args, String> {
        parse(words.iter().map(OsString::from), cwd)
    }

    fn root() -> PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn fullscreen_and_a_folder() {
        let cwd = root();
        let abs = cwd.join("abs");
        let got = parse_words(&["--fullscreen", abs.to_str().unwrap()], &cwd).unwrap();
        assert_eq!(
            got,
            Args {
                fullscreen: true,
                target: Some(Target::Folder(abs))
            }
        );
        let none = parse_words(&[], &cwd).unwrap();
        assert_eq!(
            none,
            Args {
                fullscreen: false,
                target: None
            }
        );
    }

    #[test]
    fn a_relative_folder_is_joined_to_the_cwd() {
        let cwd = root().join("work");
        let got = parse_words(&["a/b"], &cwd).unwrap();
        assert_eq!(got.target, Some(Target::Folder(cwd.join("a/b"))));
    }

    #[test]
    fn a_url_is_kept_as_it_is() {
        let url = "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root";
        let got = parse_words(&[url, "--fullscreen"], &root()).unwrap();
        assert_eq!(got.target, Some(Target::Url(url.into())));
        assert!(got.fullscreen);
    }

    #[test]
    fn an_unknown_option_and_a_second_target_are_refused() {
        let cwd = root();
        assert_eq!(
            parse_words(&["--verbose"], &cwd),
            Err("unknown option --verbose".into())
        );
        assert_eq!(
            parse_words(&["notes", "-k"], &cwd),
            Err("unknown option -k".into())
        );
        assert_eq!(
            parse_words(&["notes", "http://127.0.0.1:1/"], &cwd),
            Err("one folder or URL at most".into())
        );
    }
}
