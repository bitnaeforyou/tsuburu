//! What the console window says about itself.
//!
//! Double-clicking tsuburu opens a console window (a Terminal window on
//! macOS) that has to stay open, and to someone who did not ask for one it
//! looks like something to close. So its first lines and its title say what
//! it is and that closing it quits tsuburu, in the reader's language.
//!
//! The interface language is kept in the browser, which the program never
//! sees, so the language is the operating system's: `LC_ALL`, `LC_MESSAGES`
//! or `LANG` where one is set (Terminal on macOS sets `LANG`), and on Windows
//! the display language of the signed-in user. Whether the terminal can draw
//! it is read from `LC_ALL`, `LC_CTYPE` or `LANG`.

use std::io::{IsTerminal, Write};

use tsuburu_server::guard::Reach;

/// The languages the interface is written in. Anything else gets English.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Korean,
    Japanese,
}

impl Language {
    /// The language a locale name such as `ko_KR.UTF-8` or `ja-JP` names,
    /// if it is one tsuburu speaks besides English.
    fn from_locale(name: &str) -> Option<Self> {
        let code = name.split(['_', '-', '.', '@']).next().unwrap_or_default();
        match code.to_ascii_lowercase().as_str() {
            "ko" => Some(Self::Korean),
            "ja" => Some(Self::Japanese),
            "" => None,
            _ => Some(Self::English),
        }
    }

    /// The language of this machine, as far as the console can show it.
    pub fn of_this_machine() -> Self {
        Self::shown_with(|name| std::env::var(name).ok())
    }

    /// The language of this machine with the environment read through `var`.
    ///
    /// The language is the one messages are asked in, while what the terminal
    /// can draw is the character set it was set up with, so the two are read
    /// from different variables.
    fn shown_with(var: impl Fn(&str) -> Option<String>) -> Self {
        let language = first_set(MESSAGES_LOCALE, &var)
            .as_deref()
            .and_then(Self::from_locale)
            .or_else(platform::user_language)
            .unwrap_or(Self::English);
        if platform::console_can_show(language, first_set(CHARACTER_SET_LOCALE, &var).as_deref()) {
            language
        } else {
            Self::English
        }
    }
}

/// The variables naming the language of messages, in POSIX precedence.
const MESSAGES_LOCALE: [&str; 3] = ["LC_ALL", "LC_MESSAGES", "LANG"];

/// The variables naming the character set, in POSIX precedence.
const CHARACTER_SET_LOCALE: [&str; 3] = ["LC_ALL", "LC_CTYPE", "LANG"];

/// The first of `names` that is set and not empty.
fn first_set(names: [&str; 3], var: impl Fn(&str) -> Option<String>) -> Option<String> {
    names
        .into_iter()
        .filter_map(var)
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

/// The language the locale variables name. `C` and `POSIX` are English.
#[cfg(test)]
fn from_environment(var: impl Fn(&str) -> Option<String>) -> Option<Language> {
    first_set(MESSAGES_LOCALE, var).and_then(|value| Language::from_locale(&value))
}

/// Whether a terminal on `locale` takes the UTF-8 the program writes.
///
/// A locale names its codeset after a dot (`ko_KR.eucKR`); one that names
/// none is taken to be UTF-8, which every terminal tsuburu ships for uses.
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "a Windows console is written to in UTF-16")
)]
fn codeset_is_utf8(locale: &str) -> bool {
    let Some((_, codeset)) = locale.split_once('.') else { return true };
    let codeset = codeset.split('@').next().unwrap_or_default();
    codeset.is_empty()
        || codeset.eq_ignore_ascii_case("utf-8")
        || codeset.eq_ignore_ascii_case("utf8")
}

/// Whether a terminal with `TERM` set to `term` takes title sequences. A
/// dumb one (an editor's shell, some IDE consoles) prints them as text.
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "a Windows console title is set by a call, not a sequence")
)]
fn term_takes_titles(term: Option<&str>) -> bool {
    term.is_some_and(|term| !term.trim().is_empty() && term.trim() != "dumb")
}

/// Whether a Windows console on `code_page` can show `language`.
///
/// The program writes to a console in UTF-16, so the code page never garbles
/// the text, but the console picks its font by code page: on any but UTF-8
/// and the script's own, the font usually lacks Hangul or kana and shows a
/// box for each character, so it is written to in English instead. `0` means
/// there is no console: the text goes to a file or a pipe as UTF-8 and shows
/// wherever it is read.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "only a Windows console has a code page")
)]
fn code_page_shows(code_page: u32, language: Language) -> bool {
    const UTF8_CODE_PAGE: u32 = 65001;
    const KOREAN_CODE_PAGE: u32 = 949;
    const JAPANESE_CODE_PAGE: u32 = 932;
    match language {
        Language::English => true,
        _ if code_page == 0 || code_page == UTF8_CODE_PAGE => true,
        Language::Korean => code_page == KOREAN_CODE_PAGE,
        Language::Japanese => code_page == JAPANESE_CODE_PAGE,
    }
}

/// What the program prints once it is listening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub lines: Vec<String>,
    /// The window title, when the output is a console window.
    pub title: Option<String>,
}

/// Where the output goes, which decides whether "this window" means anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// A console or Terminal window someone can close.
    Window,
    /// A file, a pipe or a container's log, where there is no window.
    Elsewhere,
}

impl Output {
    pub fn of_stdout() -> Self {
        if std::io::stdout().is_terminal() { Self::Window } else { Self::Elsewhere }
    }
}

/// The lines for a server answering at `url`. Only a server on this machine
/// says that closing its window quits it: one on a network, the container for
/// one, is stopped by whoever runs it.
///
/// The first line is English in every language: scripts and checks read the
/// address from it, and they run on machines of any locale.
pub fn banner(language: Language, url: &str, output: Output, reach: Reach) -> Banner {
    let running = format!("tsuburu is running at {url}");
    let (window, stop, title) = match language {
        Language::English => (
            "This window is tsuburu. Closing it quits tsuburu.",
            "press ctrl+c to stop",
            format!("tsuburu {url} - closing this window quits tsuburu"),
        ),
        Language::Korean => (
            "이 창이 tsuburu입니다. 이 창을 닫으면 tsuburu가 꺼집니다.",
            "끄려면 ctrl+c를 누르세요.",
            format!("tsuburu {url} - 이 창을 닫으면 tsuburu가 꺼집니다"),
        ),
        Language::Japanese => (
            "このウィンドウが tsuburu です。閉じると tsuburu は終了します。",
            "終了するには ctrl+c を押してください。",
            format!("tsuburu {url} - このウィンドウを閉じると tsuburu は終了します"),
        ),
    };
    let in_a_window = in_a_window(output, reach);
    let mut lines = vec![running];
    if in_a_window {
        lines.push(window.to_string());
    }
    lines.push(stop.to_string());
    Banner { lines, title: in_a_window.then_some(title) }
}

/// Whether the program runs in a window on this machine that someone can
/// close, and start it from again. Only then does it say "this window", and
/// only then may Settings offer to quit it.
pub fn in_a_window(output: Output, reach: Reach) -> bool {
    output == Output::Window && reach == Reach::ThisMachine
}

/// A window title set while the program runs, put back when this is dropped.
pub struct Title(platform::Previous);

impl Title {
    pub fn set(title: &str) -> Self {
        Self(platform::set_title(title))
    }
}

impl Drop for Title {
    fn drop(&mut self) {
        platform::restore_title(&self.0);
    }
}

#[cfg(windows)]
mod platform {
    use super::{Language, code_page_shows};
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    use windows_sys::Win32::System::Console::{
        GetConsoleOutputCP, GetConsoleTitleW, SetConsoleTitleW,
    };

    /// `PRIMARYLANGID` of a `LANGID`, and the two it is compared with.
    const PRIMARY_LANGUAGE_MASK: u16 = 0x3ff;
    const LANG_KOREAN: u16 = 0x12;
    const LANG_JAPANESE: u16 = 0x11;

    /// Longer titles are cut by the console anyway.
    const TITLE_LIMIT: usize = 1024;

    pub fn user_language() -> Option<Language> {
        // SAFETY: takes no arguments and only reads the user's settings.
        let id = unsafe { GetUserDefaultUILanguage() };
        Some(match id & PRIMARY_LANGUAGE_MASK {
            LANG_KOREAN => Language::Korean,
            LANG_JAPANESE => Language::Japanese,
            _ => Language::English,
        })
    }

    pub fn console_can_show(language: Language, _locale: Option<&str>) -> bool {
        // SAFETY: takes no arguments; answers 0 when there is no console.
        let code_page = unsafe { GetConsoleOutputCP() };
        code_page_shows(code_page, language)
    }

    pub type Previous = Option<Vec<u16>>;

    pub fn set_title(title: &str) -> Previous {
        let mut previous = vec![0u16; TITLE_LIMIT];
        // SAFETY: the buffer is writable and its length is the size passed.
        let length =
            unsafe { GetConsoleTitleW(previous.as_mut_ptr(), previous.len() as u32) } as usize;
        let previous = (length > 0 && length < TITLE_LIMIT).then(|| {
            previous.truncate(length);
            previous.push(0);
            previous
        });
        write(title);
        previous
    }

    pub fn restore_title(previous: &Previous) {
        if let Some(previous) = previous {
            // SAFETY: `previous` ends in the NUL `set_title` kept on it.
            unsafe { SetConsoleTitleW(previous.as_ptr()) };
        }
    }

    fn write(title: &str) {
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        unsafe { SetConsoleTitleW(wide.as_ptr()) };
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{Language, codeset_is_utf8, term_takes_titles};
    use std::io::Write;

    /// The locale variables are all there is to ask outside Windows.
    pub fn user_language() -> Option<Language> {
        None
    }

    /// A terminal here shows what its locale's codeset can: the UTF-8 the
    /// program writes garbles on any other.
    pub fn console_can_show(language: Language, locale: Option<&str>) -> bool {
        language == Language::English || locale.is_none_or(codeset_is_utf8)
    }

    /// Whether a title was set. The old one is kept on the terminal's own
    /// stack, not here.
    pub enum Previous {
        Saved,
        Untouched,
    }

    /// Saves the title on the terminal's own stack, then sets it. A terminal
    /// that keeps no stack ignores the first sequence.
    pub fn set_title(title: &str) -> Previous {
        if !term_takes_titles(std::env::var("TERM").ok().as_deref()) {
            return Previous::Untouched;
        }
        let title: String = title.chars().filter(|c| !c.is_control()).collect();
        write(&format!("\x1b[22;0t\x1b]0;{title}\x07"));
        Previous::Saved
    }

    /// Clears the title before popping the saved one, so a terminal with no
    /// stack is not left saying that closing it quits a program that has
    /// already quit.
    pub fn restore_title(previous: &Previous) {
        if let Previous::Saved = previous {
            write("\x1b]0;\x07\x1b[23;0t");
        }
    }

    fn write(sequence: &str) {
        let mut out = std::io::stdout().lock();
        // The title is a courtesy: a terminal that cannot take it changes
        // nothing about the server, so a failed write is left alone.
        let _ = out.write_all(sequence.as_bytes()).and_then(|()| out.flush());
    }
}

/// Prints `banner`, setting its title first. The title is put back when the
/// returned value is dropped.
pub fn show(banner: &Banner) -> Option<Title> {
    let title = banner.title.as_deref().map(Title::set);
    let mut out = std::io::stdout().lock();
    for line in &banner.lines {
        // Same as `println!`, which panics only when stdout is gone.
        writeln!(out, "{line}").expect("stdout is writable");
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "http://127.0.0.1:8421/";

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn locale_names_are_read_by_their_language() {
        assert_eq!(Language::from_locale("ko_KR.UTF-8"), Some(Language::Korean));
        assert_eq!(Language::from_locale("ja-JP"), Some(Language::Japanese));
        assert_eq!(Language::from_locale("KO"), Some(Language::Korean));
        assert_eq!(Language::from_locale("en_US.UTF-8"), Some(Language::English));
        assert_eq!(Language::from_locale("C.UTF-8"), Some(Language::English));
        assert_eq!(Language::from_locale("POSIX"), Some(Language::English));
        assert_eq!(Language::from_locale("de_DE@euro"), Some(Language::English));
        assert_eq!(Language::from_locale(""), None);
    }

    #[test]
    fn the_first_locale_variable_set_wins() {
        let set = env(&[("LC_ALL", "ja_JP.UTF-8"), ("LANG", "ko_KR.UTF-8")]);
        assert_eq!(from_environment(set), Some(Language::Japanese));
        let set = env(&[("LC_ALL", ""), ("LC_MESSAGES", " "), ("LANG", "ko_KR.UTF-8")]);
        assert_eq!(from_environment(set), Some(Language::Korean));
        assert_eq!(from_environment(env(&[])), None);
    }

    #[test]
    fn a_locale_on_another_codeset_is_not_written_utf8() {
        assert!(codeset_is_utf8("ko_KR.UTF-8"));
        assert!(codeset_is_utf8("ja_JP.utf8"));
        assert!(codeset_is_utf8("ko_KR"));
        assert!(codeset_is_utf8("ko_KR.UTF-8@euro"));
        assert!(!codeset_is_utf8("ko_KR.eucKR"));
        assert!(!codeset_is_utf8("ja_JP.eucJP"));
        assert!(!codeset_is_utf8("ja_JP.SJIS@cjk"));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_terminal_on_another_codeset_is_written_to_in_english() {
        assert!(!platform::console_can_show(Language::Korean, Some("ko_KR.eucKR")));
        assert!(!platform::console_can_show(Language::Japanese, Some("ja_JP.eucJP")));
        assert!(platform::console_can_show(Language::Korean, Some("ko_KR.UTF-8")));
        assert!(platform::console_can_show(Language::English, Some("en_US.ISO8859-1")));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_character_set_comes_from_the_ctype_locale() {
        // Messages asked for in Korean on a terminal set up for EUC-KR.
        let set = env(&[("LC_MESSAGES", "ko_KR.UTF-8"), ("LANG", "ko_KR.eucKR")]);
        assert_eq!(Language::shown_with(set), Language::English);
        let set = env(&[("LC_MESSAGES", "ko_KR.UTF-8"), ("LC_CTYPE", "ko_KR.eucKR")]);
        assert_eq!(Language::shown_with(set), Language::English);
        // A UTF-8 terminal whose messages locale names another codeset.
        let set = env(&[("LC_MESSAGES", "ja_JP.eucJP"), ("LC_CTYPE", "ja_JP.UTF-8")]);
        assert_eq!(Language::shown_with(set), Language::Japanese);
        let set = env(&[("LC_CTYPE", "en_US.UTF-8"), ("LANG", "ko_KR.UTF-8")]);
        assert_eq!(Language::shown_with(set), Language::Korean);
        let set = env(&[("LC_ALL", "ko_KR.eucKR"), ("LC_CTYPE", "ko_KR.UTF-8")]);
        assert_eq!(Language::shown_with(set), Language::English);
    }

    #[test]
    fn a_dumb_terminal_gets_no_title() {
        assert!(term_takes_titles(Some("xterm-256color")));
        assert!(!term_takes_titles(Some("dumb")));
        assert!(!term_takes_titles(Some("")));
        assert!(!term_takes_titles(None));
    }

    #[test]
    fn a_console_that_cannot_draw_the_script_is_written_to_in_english() {
        assert!(code_page_shows(437, Language::English));
        assert!(code_page_shows(949, Language::Korean));
        assert!(code_page_shows(932, Language::Japanese));
        assert!(code_page_shows(65001, Language::Korean));
        assert!(code_page_shows(65001, Language::Japanese));
        assert!(code_page_shows(0, Language::Korean));
        assert!(!code_page_shows(437, Language::Korean));
        assert!(!code_page_shows(932, Language::Korean));
        assert!(!code_page_shows(949, Language::Japanese));
        assert!(!code_page_shows(1252, Language::Japanese));
    }

    #[test]
    fn a_window_says_what_it_is_and_the_address() {
        let shown = banner(Language::Korean, URL, Output::Window, Reach::ThisMachine);
        assert_eq!(
            shown.lines,
            [
                "tsuburu is running at http://127.0.0.1:8421/",
                "이 창이 tsuburu입니다. 이 창을 닫으면 tsuburu가 꺼집니다.",
                "끄려면 ctrl+c를 누르세요.",
            ]
        );
        let title = shown.title.unwrap();
        assert!(title.contains(URL) && title.contains("닫으면"), "{title}");
    }

    #[test]
    fn english_keeps_the_line_scripts_read_the_address_from() {
        let shown = banner(Language::English, URL, Output::Window, Reach::ThisMachine);
        assert_eq!(shown.lines[0], "tsuburu is running at http://127.0.0.1:8421/");
        assert_eq!(shown.lines[1], "This window is tsuburu. Closing it quits tsuburu.");
        assert_eq!(shown.lines[2], "press ctrl+c to stop");
    }

    #[test]
    fn every_language_names_the_address_and_the_window() {
        for language in [Language::English, Language::Korean, Language::Japanese] {
            let shown = banner(language, URL, Output::Window, Reach::ThisMachine);
            assert_eq!(
                shown.lines[0], "tsuburu is running at http://127.0.0.1:8421/",
                "{language:?}: scripts read the address from this line"
            );
            assert_eq!(shown.lines.len(), 3, "{language:?}");
            assert!(shown.title.is_some_and(|t| t.contains(URL)), "{language:?}");
        }
    }

    #[test]
    fn only_a_window_on_this_machine_counts_as_one() {
        assert!(in_a_window(Output::Window, Reach::ThisMachine));
        assert!(!in_a_window(Output::Elsewhere, Reach::ThisMachine));
        assert!(!in_a_window(Output::Window, Reach::Network));
        assert!(!in_a_window(Output::Elsewhere, Reach::Network));
    }

    #[test]
    fn no_window_is_mentioned_where_there_is_none() {
        for (output, reach) in [
            (Output::Elsewhere, Reach::ThisMachine),
            (Output::Window, Reach::Network),
            (Output::Elsewhere, Reach::Network),
        ] {
            let shown = banner(Language::English, URL, output, reach);
            assert_eq!(
                shown.lines,
                ["tsuburu is running at http://127.0.0.1:8421/", "press ctrl+c to stop"],
                "{output:?} {reach:?}"
            );
            assert_eq!(shown.title, None);
        }
    }
}
