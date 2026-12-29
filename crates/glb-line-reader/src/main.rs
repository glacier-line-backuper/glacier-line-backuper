use anyhow::Result;
use clap::{Parser, Subcommand};
use glb_line_reader::mask;
use glb_line_reader::ui::{Node, Role};

#[derive(Parser)]
#[command(
    version,
    about = "Reads chats from the LINE app signed in on this device"
)]
struct Cli {
    /// Read LINE on an Android device connected through adb, not the LINE app of this computer
    #[arg(long, global = true)]
    android: bool,
    /// The serial number of the Android device, if several are connected
    #[arg(long, global = true)]
    serial: Option<String>,
    #[command(subcommand)]
    command: Command,
}

/// Read LINE's window both ways and say how far they agree.
fn compare() -> Result<()> {
    #[cfg(windows)]
    {
        use glb_line_reader::ui::Screen;
        // SAFETY: set before anything else of this program runs beside it.
        unsafe { std::env::set_var("GLB_READER_NO_COVER", "1") };
        let mut line = glb_line_reader::windows::WinLine::connect()?;
        line.begin()?;
        let outcome = line.picture_against_window();
        line.end();
        let (agreement, language) = outcome?;
        println!(
            "{}",
            serde_json::json!({
                "event": "compared",
                "language": language,
                "texts": agreement.texts,
                "exact": agreement.exact,
                "characters": agreement.characters,
                "found": agreement.found,
                "read": agreement.read,
            })
        );
        Ok(())
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!(
            "comparing the window with its picture is only there for LINE for Windows; on \
             Android, --method hybrid tells the same at the end of a run"
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Method {
    Auto,
    Screen,
    Export,
    Files,
    Ocr,
    Hybrid,
}

/// The device chosen on the command line.
static DEVICE: std::sync::OnceLock<glb_line_reader::Device> = std::sync::OnceLock::new();

/// One picture from standard input, read by macOS, as JSON on standard output.
fn recognize(languages: &str, apart: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::io::Read;
        let mut png = Vec::new();
        std::io::stdin().read_to_end(&mut png)?;
        let lines = glb_line_reader::macocr::Vision::new(languages)?.here(&png, apart)?;
        println!("{}", glb_line_reader::macocr::to_json(&lines));
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (languages, apart);
        anyhow::bail!("this is the text recognition of macOS, and this is not a Mac")
    }
}

/// The recognizer `--ocr` names: `macos` is the one macOS brings along, anything else is how
/// Tesseract is run.
fn recognizer(how: &str, languages: &str) -> Result<Box<dyn glb_line_reader::ocr::Recognizer>> {
    if how.trim().eq_ignore_ascii_case("macos") {
        #[cfg(target_os = "macos")]
        return Ok(Box::new(glb_line_reader::macocr::Vision::new(languages)?));
        #[cfg(not(target_os = "macos"))]
        anyhow::bail!("`--ocr macos` is the text recognition of macOS, and this is not a Mac");
    }
    if how.trim().starts_with("http://") {
        return Ok(Box::new(glb_line_reader::vlm::VisionModel::new(
            how.trim(),
        )?));
    }
    Ok(Box::new(glb_line_reader::ocr::Tesseract::new(
        how, languages,
    )?))
}

fn connect_desktop() -> Result<(Box<dyn glb_line_reader::ui::Screen>, &'static str)> {
    glb_line_reader::connect(DEVICE.get().expect("set in main"))
}

#[derive(Subcommand)]
enum Command {
    /// Show the structure of LINE's window with its texts masked, to diagnose a new LINE version
    Probe {
        /// Show the texts as they are. They are your chats: do not post the output anywhere
        #[arg(long)]
        unmasked: bool,
    },
    /// Compare what LINE tells of its window with what can be read from a picture of it
    /// (Windows): shows only how far the two agree, nothing of what the chats say
    Compare,
    /// Read the text in one PNG picture given on standard input with the recognition of
    /// macOS, and write its lines as JSON: what the reader runs when it wants a picture read
    /// by a program of its own
    #[command(hide = true)]
    Recognize {
        #[arg(long, default_value = "chi_tra+eng")]
        languages: String,
        /// What is between spaces each for itself
        #[arg(long)]
        apart: bool,
    },
    /// Read the chats and write one transcript file per chat into a folder
    Sync {
        /// The folder the transcripts go to
        #[arg(long)]
        out: std::path::PathBuf,
        /// Only the last so many days (and only chats with messages in them)
        #[arg(long)]
        days: Option<u32>,
        /// Only the chat with this title; may be given several times
        #[arg(long = "chat")]
        chats: Vec<String>,
        /// Leave out the chat with this title; may be given several times
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        /// Leave out chats that may have unread messages: reading a chat marks it as read
        #[arg(long)]
        skip_unread: bool,
        /// Stop after this many chats
        #[arg(long)]
        max_chats: Option<usize>,
        /// Give up on one chat after this many seconds, keeping what was read
        #[arg(long)]
        chat_seconds: Option<u64>,
        /// How to read. `screen`: look at LINE's window. `export`: have LINE write each chat
        /// into a text file itself. `files`: read LINE's own databases, opening no chat
        /// (Android only, on a device that allows it). `ocr`: recognize the text in pictures
        /// of the screen (Android only; needs Tesseract). `auto`: the best that works here
        #[arg(long, value_enum, default_value_t = Method::Auto)]
        method: Method,
        /// For `--method ocr` and `hybrid`: `macos` for the text recognition macOS brings
        /// along, or how Tesseract is run
        #[arg(long, default_value = "tesseract", env = "GLB_OCR")]
        ocr: String,
        /// For `--method ocr`: the languages of the chats, as Tesseract names them
        #[arg(long, default_value = "chi_tra+eng", env = "GLB_OCR_LANGUAGES")]
        ocr_languages: String,
        /// A file to keep how far each chat was read, so that a chat nothing was written in
        /// since the last run is left out
        #[arg(long)]
        state: Option<std::path::PathBuf>,
        /// Do not put a cover over LINE's window while its chats are read
        #[arg(long)]
        no_cover: bool,
        /// Leave out photos, videos, voice messages and files: only what the chats say
        #[arg(long)]
        no_media: bool,
        /// A folder for the photos, videos and files LINE saves itself, where they are to
        /// stay: LINE for Windows saves each once only and shows from then on where it went.
        /// Without it they go to `--out` like everything else
        #[arg(long)]
        media_dir: Option<std::path::PathBuf>,
    },
    /// Show how the message list hands out its rows while it is moved (diagnosis, Mac only)
    Rows {
        /// Open the chat at this place of the chat list first
        #[arg(long)]
        open: Option<usize>,
        #[arg(long, default_value_t = 2)]
        steps: u32,
        #[arg(long, default_value_t = 300.0)]
        scroll: f64,
    },
    /// Have LINE save the first photo wholly in view of the open chat (diagnosis, Mac and
    /// Windows)
    Photo {
        /// The folder the photo goes to
        out: std::path::PathBuf,
        /// The photo is one the signed-in user sent
        #[arg(long)]
        own: bool,
    },
    /// Click at a place on the screen and show LINE's other windows (diagnosis, Mac only)
    Click {
        x: f64,
        y: f64,
        #[arg(long)]
        twice: bool,
        #[arg(long)]
        right: bool,
    },
    /// Press the button with this label in the main window and show what opens (diagnosis, Mac only)
    Press {
        label: String,
        /// Then press the item with this label in what opened
        #[arg(long)]
        then: Option<String>,
    },
    /// Show LINE's windows other than the main one (diagnosis, Mac only)
    Windows {
        /// Press this key first
        #[arg(long)]
        key: Option<u16>,
        /// Press the element with this number first
        #[arg(long)]
        press: Option<usize>,
        #[arg(long, default_value_t = 0)]
        flags: u64,
        /// Put this text into the field with this number first
        #[arg(long)]
        set: Option<usize>,
        #[arg(long)]
        text: Option<String>,
    },
    /// List the chats LINE shows right now, with their texts masked
    Chats {
        /// Move the list by this much first
        #[arg(long)]
        scroll: Option<f64>,
    },
    /// Turn the wheel over the message list and say what moved (diagnosis)
    ScrollTest {
        #[arg(long, default_value_t = 3)]
        steps: u32,
        #[arg(long)]
        down: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let device = if cli.android || cli.serial.is_some() {
        glb_line_reader::Device::Android(cli.serial)
    } else {
        glb_line_reader::Device::Desktop
    };
    let _ = DEVICE.set(device);
    match cli.command {
        Command::Probe { unmasked } => probe(unmasked),
        Command::Compare => compare(),
        Command::Recognize { languages, apart } => recognize(&languages, apart),
        Command::Sync {
            out,
            days,
            chats,
            exclude,
            skip_unread,
            max_chats,
            chat_seconds,
            method,
            ocr,
            ocr_languages,
            state,
            no_cover,
            no_media,
            media_dir,
        } => sync(
            out,
            days,
            chats,
            exclude,
            skip_unread,
            max_chats,
            chat_seconds,
            method,
            (ocr, ocr_languages),
            state,
            no_cover,
            no_media,
            media_dir,
        ),
        Command::Chats { scroll } => chats(scroll),
        Command::Windows {
            key,
            press,
            flags,
            set,
            text,
        } => windows(key, press, flags, set, text),
        Command::Press { label, then } => press(&label, then.as_deref()),
        Command::Rows {
            open,
            steps,
            scroll,
        } => rows(open, steps, scroll),
        Command::Click { x, y, twice, right } => click(x, y, twice, right),
        Command::Photo { out, own } => photo(&out, own),
        Command::ScrollTest { steps, down } => scroll_test(steps, down),
    }
}

fn probe(unmasked: bool) -> Result<()> {
    let (mut screen, _) = connect_desktop()?;
    let root = screen.read()?;
    println!("# {}", screen.describe());
    print_node(&root, 0, unmasked);
    #[cfg(target_os = "macos")]
    {
        // What the lists can be asked to do decides how older messages are reached.
        let mac = glb_line_reader::macos::MacLine::connect()?;
        let mut mac = mac;
        let root = glb_line_reader::ui::Screen::read(&mut mac)?;
        println!("# {}", mac.window_state());
        for node in root.walk() {
            if node.role == Role::List {
                println!("# list {:?}", node.frame);
                println!("#   actions: {:?}", mac.actions(node.handle)?);
                println!("#   attributes: {:?}", mac.attributes(node.handle)?);
                if let Some(row) = node.children.first() {
                    println!(
                        "#   first child {}: {:?}",
                        row.native_role,
                        mac.actions(row.handle)?
                    );
                }
            }
        }
    }
    Ok(())
}

fn print_node(node: &Node, depth: usize, unmasked: bool) {
    let show = |text: &str| {
        if unmasked {
            text.to_string()
        } else {
            mask(text)
        }
    };
    let mut line = format!("{}{}", "  ".repeat(depth), node.native_role);
    if !node.label.is_empty() {
        line.push_str(&format!(" label={:?}", show(&node.label)));
    }
    if !node.value.is_empty() {
        line.push_str(&format!(" value={:?}", show(&node.value)));
    }
    line.push_str(&format!(
        " [{:.0},{:.0} {:.0}x{:.0}]",
        node.frame.x, node.frame.y, node.frame.width, node.frame.height
    ));
    println!("{line}");
    for child in &node.children {
        print_node(child, depth + 1, unmasked);
    }
}

fn scroll_test(steps: u32, down: bool) -> Result<()> {
    let (mut screen, _) = connect_desktop()?;
    screen.begin()?;
    let root = screen.read()?;
    let window = glb_line_reader::line::Window::of(&root);
    let list = window.message_list.expect("a message list").frame;
    if let Some(title) = std::env::var_os("GLB_READER_OPEN") {
        // Open another chat first: its list starts untouched.
        let chats = window.chat_list.expect("a chat list").frame;
        let title = title.to_string_lossy().to_string();
        let rows = screen.rows_in_view(chats)?;
        let buttons: Vec<&Node> = rows
            .iter()
            .flat_map(|row| row.walk())
            .filter(|n| n.role == Role::Button && !n.text().is_empty())
            .collect();
        let button = match title.parse::<usize>() {
            Ok(index) => buttons[index],
            Err(_) => buttons
                .into_iter()
                .find(|n| n.text().starts_with(&title))
                .expect("that chat in view"),
        };
        screen.press(button.handle)?;
        std::thread::sleep(std::time::Duration::from_millis(1500));
        screen.read()?;
    }
    for step in 0..=steps {
        let rows = screen.rows_in_view(list)?;
        println!("step {step}: {} rows in view", rows.len());
        for row in &rows {
            let text = row
                .walk()
                .into_iter()
                .find(|n| n.role == Role::Text)
                .map(|n| mask(n.text()));
            println!(
                "   {:>7.0} {:>4.0} {:?}",
                row.frame.y,
                row.frame.height,
                text.map(|t| t.chars().take(40).collect::<String>())
            );
        }
        if step < steps {
            screen.scroll(list, if down { -300.0 } else { 300.0 })?;
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
    }
    Ok(())
}

fn chats(scroll: Option<f64>) -> Result<()> {
    let (mut screen, _) = connect_desktop()?;
    screen.begin()?;
    let root = screen.read()?;
    let window = glb_line_reader::line::Window::of(&root);
    println!("open chat: {:?}", window.title.as_deref().map(mask));
    let list = window.chat_list.expect("a chat list").frame;
    if let Some(distance) = scroll {
        screen.scroll(list, distance)?;
        std::thread::sleep(std::time::Duration::from_millis(900));
    }
    for row in screen.rows_in_view(list)? {
        println!(
            "{:>6.0} {:>4.0} {} {}",
            row.frame.y,
            row.frame.height,
            row.native_role,
            mask(row.text())
        );
        for inner in row.walk().into_iter().skip(1) {
            println!("        {} {}", inner.native_role, mask(inner.text()));
        }
    }
    Ok(())
}

/// Progress goes to standard output as one JSON object per line, for the program that runs this.
fn report(event: &str, fields: serde_json::Value) {
    let mut object = serde_json::json!({ "event": event });
    if let (Some(object), Some(fields)) = (object.as_object_mut(), fields.as_object()) {
        object.extend(fields.clone());
    }
    println!("{object}");
}

/// What lets a run be paused: told about on the output, steered through the input, where the
/// program that started this one writes `pause`, `resume` or `stop`, one word per line.
fn control() -> std::sync::Arc<glb_line_reader::control::Control> {
    use glb_line_reader::control::{Control, Notice};
    let control = std::sync::Arc::new(Control::new(|notice| match notice {
        Notice::Paused => report("paused", serde_json::json!({})),
        Notice::Resumed => report("resumed", serde_json::json!({})),
        Notice::Progress { done, total } => report(
            "progress",
            serde_json::json!({ "done": done, "total": total }),
        ),
    }));
    let steered = std::sync::Arc::clone(&control);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            match line.trim() {
                "pause" => steered.want_pause(true),
                "resume" => steered.want_pause(false),
                "stop" => steered.want_stop(),
                _ => {}
            }
        }
    });
    control
}

#[allow(clippy::too_many_arguments)]
fn sync(
    out: std::path::PathBuf,
    days: Option<u32>,
    chats: Vec<String>,
    exclude: Vec<String>,
    skip_unread: bool,
    max_chats: Option<usize>,
    chat_seconds: Option<u64>,
    method: Method,
    ocr: (String, String),
    state: Option<std::path::PathBuf>,
    no_cover: bool,
    no_media: bool,
    media_dir: Option<std::path::PathBuf>,
) -> Result<()> {
    use glb_line_reader::line::{Chat, Options, Reader, Saving};
    let android = matches!(DEVICE.get(), Some(glb_line_reader::Device::Android(_)));
    std::fs::create_dir_all(&out)?;
    let out = out.canonicalize()?;
    let kept = match media_dir {
        Some(folder) => {
            std::fs::create_dir_all(&folder)?;
            Some(folder.canonicalize()?)
        }
        None => None,
    };
    let options = Options {
        since: days.map(|days| {
            chrono::Local::now().date_naive() - chrono::Duration::days(i64::from(days))
        }),
        only: chats,
        except: exclude,
        skip_unread,
        max_chats,
        per_chat: chat_seconds.map(std::time::Duration::from_secs),
        folder: out.clone(),
        kept,
        saving: match method {
            Method::Export => Saving::Only,
            Method::Screen | Method::Ocr | Method::Hybrid => Saving::Never,
            // A phone's export needs what reading its files needs, and those were tried first.
            _ if android => Saving::Never,
            _ => Saving::Wanted,
        },
        known: state,
        photos: !no_media,
    };
    if no_cover {
        // SAFETY: nothing else runs yet that could read the environment at the same time.
        unsafe { std::env::set_var("GLB_READER_NO_COVER", "1") };
    }
    let mut number = 0usize;
    // The clock of the device the app runs on, where that is not this computer: the times in
    // what is read off it are that device's.
    let clock = std::cell::Cell::new(None::<i32>);
    let mut take = |chat: Chat| -> Result<()> {
        number += 1;
        match chat {
            Chat::Saved {
                title,
                file,
                pictures,
            } => {
                report(
                    "chat",
                    serde_json::json!({
                        "kind": "line-export",
                        "file": file.file_name().map(|n| n.to_string_lossy().to_string()),
                        "title": title.clone(),
                        "utc_offset": clock.get(),
                    }),
                );
                // Pictures of its photos follow the chat they belong to.
                if let Some(pictures) = pictures {
                    let name = format!("chat-{number:04}-pictures.json");
                    let partial = out.join(format!("{name}.part"));
                    std::fs::write(&partial, serde_json::to_vec(&pictures)?)?;
                    std::fs::rename(&partial, out.join(&name))?;
                    report(
                        "chat",
                        serde_json::json!({
                            "kind": "pictures",
                            "file": name,
                            "title": title,
                            "utc_offset": clock.get(),
                        }),
                    );
                }
            }
            Chat::Read(transcript) => {
                let name = format!("chat-{number:04}.json");
                // Written under another name first: the backup must never pick up half a file.
                let partial = out.join(format!("{name}.part"));
                std::fs::write(&partial, serde_json::to_vec(&transcript)?)?;
                std::fs::rename(&partial, out.join(&name))?;
                report(
                    "chat",
                    serde_json::json!({
                        "kind": "transcript",
                        "file": name,
                        "title": transcript.title,
                        "lines": transcript.lines.len(),
                        "reached_start": transcript.reached_start,
                        "gaps": transcript.gaps,
                        "utc_offset": clock.get(),
                    }),
                );
            }
        }
        Ok(())
    };

    // LINE's own files first, where the device lets them be read: quicker, exact, and no chat
    // is opened, so nothing is marked as read.
    if let (glb_line_reader::Device::Android(serial), true) = (
        DEVICE.get().expect("set in main"),
        matches!(method, Method::Auto | Method::Files),
    ) {
        let android = glb_line_reader::android::AndroidLine::connect(serial.clone())?;
        // The copies hold every chat: they stay in a folder of their own and go when read.
        let copies = out.join(".line-files");
        let _ = std::fs::remove_dir_all(&copies);
        std::fs::create_dir_all(&copies)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o700))?;
        }
        // The photos, videos, voice messages and files the device holds go next to the
        // transcripts, each under a name of its own.
        let mut held: Option<std::collections::HashMap<String, u64>> = None;
        let mut fetched = 0usize;
        let mut fetch = |chat: &str, wanted: &glb_line_reader::files::Wanted| {
            const LARGEST: u64 = 512 * 1024 * 1024;
            if no_media {
                return None;
            }
            let held = held.get_or_insert_with(|| android.media_files());
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!(
                    "media: {} files held, asked for {}/{} {}",
                    held.len(),
                    mask(chat),
                    wanted.id,
                    wanted.kind
                );
            }
            let whole = held.get(&format!("{chat}/{}", wanted.id)).copied();
            // Of a photo the small picture will do where the device does not hold the photo.
            let (name, preview) = match whole {
                Some(size) if size > 0 && size <= LARGEST => (wanted.id.clone(), false),
                _ if wanted.kind == "image"
                    && held.contains_key(&format!("{chat}/{}.thumb", wanted.id)) =>
                {
                    (format!("{}.thumb", wanted.id), true)
                }
                _ => return None,
            };
            let bytes = android
                .media_file(chat, &name)
                .ok()
                .filter(|b| !b.is_empty())?;
            fetched += 1;
            let file = format!("media-{fetched:06}");
            let partial = out.join(format!("{file}.part"));
            std::fs::write(&partial, bytes).ok()?;
            std::fs::rename(&partial, out.join(&file)).ok()?;
            Some(glb_line_reader::line::Media {
                file,
                kind: wanted.kind,
                name: wanted.name.map(str::to_string),
                preview,
            })
        };
        let outcome = android.copy_files(&copies).and_then(|()| {
            report(
                "started",
                serde_json::json!({ "source": "line-android", "method": "files" }),
            );
            glb_line_reader::files::read(&copies, "line-android", &options, &mut fetch, &mut take)
        });
        let _ = std::fs::remove_dir_all(&copies);
        match outcome {
            Ok(read) => {
                report("finished", serde_json::json!({ "chats": read }));
                return Ok(());
            }
            Err(error) if method == Method::Files => return Err(error),
            Err(error) => report("note", serde_json::json!({ "text": format!("{error:#}") })),
        }
    } else if method == Method::Files {
        anyhow::bail!("LINE's own files can only be read on an Android device (--android)");
    }

    let (mut screen, source) = if matches!(method, Method::Ocr | Method::Hybrid) {
        let glb_line_reader::Device::Android(serial) = DEVICE.get().expect("set in main") else {
            anyhow::bail!(
                "reading LINE from pictures of its screen is only there for an Android device \
                 (--android)"
            );
        };
        let phone = glb_line_reader::android::AndroidLine::connect(serial.clone())?;
        let recognizer = recognizer(&ocr.0, &ocr.1)?;
        let screen: Box<dyn glb_line_reader::ui::Screen> = if method == Method::Hybrid {
            Box::new(glb_line_reader::ocr::HybridPhone::new(phone, recognizer))
        } else {
            Box::new(glb_line_reader::ocr::RecognizedPhone::new(
                phone, recognizer,
            ))
        };
        (screen, "line-android")
    } else {
        connect_desktop()?
    };
    report(
        "started",
        serde_json::json!({
            "source": source,
            "method": match method {
                Method::Export => "export",
                Method::Ocr => "ocr",
                Method::Hybrid => "hybrid",
                // On a computer LINE is asked to save each chat; the screen is read only
                // where a chat cannot be saved.
                Method::Auto if !android => "export",
                _ => "screen",
            },
            "device": screen.describe(),
        }),
    );
    clock.set(screen.utc_offset_minutes());
    let mut reader = Reader::new(screen.as_mut(), source, options, control());
    let read = reader.read_all(take)?;
    report(
        "finished",
        serde_json::json!({ "chats": read, "left_out": reader.left_out() }),
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn rows(_: Option<usize>, _: u32, _: f64) -> Result<()> {
    anyhow::bail!("only on a Mac")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn photo(_: &std::path::Path, _: bool) -> Result<()> {
    anyhow::bail!("only on a Mac or on Windows")
}

/// The lowest row wholly in view of the open chat that LINE draws links for saving under,
/// saved through them.
#[cfg(windows)]
fn photo(out: &std::path::Path, _: bool) -> Result<()> {
    use anyhow::Context as _;
    use glb_line_reader::ui::Screen;
    let mut line = glb_line_reader::windows::WinLine::connect()?;
    line.begin()?;
    let root = line.read()?;
    let list = glb_line_reader::line::Window::of(&root)
        .message_list
        .map(|n| n.frame)
        .context("no chat is open in LINE's window")?;
    let rows = line.rows_in_view(list)?;
    std::fs::create_dir_all(out)?;
    let mut saved = false;
    for row in rows
        .iter()
        .rev()
        .filter(|row| row.frame.y >= list.y && row.frame.bottom() <= list.bottom())
    {
        let parts: Vec<String> = row.text().split(", ").map(glb_line_reader::mask).collect();
        println!("a row {:.0} high, its parts {parts:?}", row.frame.height);
        if row.frame.height < 100.0 {
            continue;
        }
        let started = std::time::Instant::now();
        match line.photo_of_row(row.handle, false, out, "photo-test")? {
            Some(file) => {
                println!(
                    "saved a file ending in {:?} of {} bytes in {:.1} s",
                    file.extension(),
                    std::fs::metadata(&file)?.len(),
                    started.elapsed().as_secs_f64()
                );
                saved = true;
                break;
            }
            None => println!("nothing saved for that row"),
        }
    }
    if !saved {
        println!("nothing saved");
    }
    line.end();
    Ok(())
}

#[cfg(target_os = "macos")]
fn photo(out: &std::path::Path, own: bool) -> Result<()> {
    use glb_line_reader::ui::Screen;
    let mut mac = glb_line_reader::macos::MacLine::connect()?;
    mac.begin()?;
    let root = mac.read()?;
    let list = glb_line_reader::line::Window::of(&root)
        .message_list
        .map(|n| n.frame)
        .expect("a message list");
    let rows = mac.rows_in_view(list)?;
    let row = rows
        .iter()
        .find(|row| {
            row.text()
                .split(", ")
                .any(|part| ["照片", "Photo"].contains(&part))
                && row.frame.y >= list.y
                && row.frame.bottom() <= list.bottom()
        })
        .or_else(|| {
            rows.iter().find(|row| {
                row.text()
                    .split(", ")
                    .any(|part| ["檔案", "File"].contains(&part))
                    && row.frame.y >= list.y
                    && row.frame.bottom() <= list.bottom()
            })
        })
        .expect("a photo or a file wholly in view");
    std::fs::create_dir_all(out)?;
    let started = std::time::Instant::now();
    let is_file = row
        .text()
        .split(", ")
        .any(|part| ["檔案", "File"].contains(&part));
    if is_file {
        let own = own
            || ["檔案, ", "File, "]
                .iter()
                .any(|word| row.text().starts_with(word));
        let today = chrono::Local::now().date_naive();
        match mac.file_of_row(row.handle, own, out, "file-test", "", today)? {
            Some(file) => println!(
                "saved a file ending in {:?} of {} bytes in {:.1} s",
                file.extension(),
                std::fs::metadata(&file)?.len(),
                started.elapsed().as_secs_f64()
            ),
            None => println!("no file saved"),
        }
        mac.end();
        return Ok(());
    }
    // A message of one's own begins with what it is, not with who sent it.
    let own = own
        || ["照片, ", "Photo, "]
            .iter()
            .any(|word| row.text().starts_with(word));
    match mac.photo_of_row(row.handle, own, out, "photo-test")? {
        Some(file) => println!(
            "saved a file ending in {:?} of {} bytes in {:.1} s",
            file.extension(),
            std::fs::metadata(&file)?.len(),
            started.elapsed().as_secs_f64()
        ),
        None => println!("nothing saved"),
    }
    mac.end();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn click(_: f64, _: f64, _: bool, _: bool) -> Result<()> {
    anyhow::bail!("only on a Mac")
}

#[cfg(target_os = "macos")]
fn click(x: f64, y: f64, twice: bool, right: bool) -> Result<()> {
    use glb_line_reader::ui::Screen;
    let mut mac = glb_line_reader::macos::MacLine::connect()?;
    mac.begin()?;
    mac.click(x, y, twice, right)?;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    windows(None, None, 0, None, None)
}

#[cfg(target_os = "macos")]
fn rows(open: Option<usize>, steps: u32, scroll: f64) -> Result<()> {
    use glb_line_reader::ui::Screen;
    let mut mac = glb_line_reader::macos::MacLine::connect()?;
    mac.begin()?;
    let root = mac.read()?;
    let window = glb_line_reader::line::Window::of(&root);
    let mut list = window.message_list.map(|n| n.frame);
    if let Some(index) = open {
        let chats = window.chat_list.expect("a chat list").frame;
        let rows = mac.rows_in_view(chats)?;
        let buttons: Vec<&Node> = rows
            .iter()
            .flat_map(|row| row.walk())
            .filter(|n| n.role == Role::Button && !n.text().is_empty())
            .collect();
        mac.press(buttons[index].handle)?;
        std::thread::sleep(std::time::Duration::from_millis(2000));
        let root = mac.read()?;
        list = glb_line_reader::line::Window::of(&root)
            .message_list
            .map(|n| n.frame);
    }
    let list = list.expect("a message list");
    println!("list {:.0}..{:.0}", list.y, list.bottom());
    for step in 0..=steps {
        // What a row says is not shown: only where it is, how long its text is, and whether
        // it holds one of the words LINE writes in place of a photo or a file.
        let rows = mac.rows_in_view(list)?;
        let line: Vec<String> = rows
            .iter()
            .map(|row| {
                let text = row.text();
                let has = |words: &[&str]| text.split(", ").any(|part| words.contains(&part));
                let mark = if has(&["照片", "圖片", "Photo"]) {
                    // How the row is built, with the words LINE itself puts in kept.
                    let parts: Vec<String> = text
                        .split(", ")
                        .map(|part| {
                            let own = ["照片", "圖片", "已讀", "Read"]
                                .iter()
                                .any(|word| part.starts_with(word));
                            if own && part.chars().count() <= 6 {
                                glb_line_reader::mask(part)
                                    .replace("字字", &part.chars().take(2).collect::<String>())
                            } else {
                                format!("{}:{}", part.chars().count(), glb_line_reader::mask(part))
                            }
                        })
                        .collect();
                    format!("P[{}]", parts.join("/"))
                } else if has(&["影片", "Video", "動畫", "視訊"]) {
                    "V".to_string()
                } else if has(&["檔案", "File"]) {
                    "F".to_string()
                } else if has(&["貼圖", "Sticker"]) {
                    "S".to_string()
                } else {
                    // Of a high row that says little, how long its parts are: what LINE
                    // says of a kind of message this program does not know yet.
                    let parts: Vec<String> = text
                        .split(", ")
                        .map(|part| part.chars().count().to_string())
                        .collect();
                    // What LINE says of a video has its length in it: those words are LINE's.
                    let lineish = text.split(", ").any(|part| {
                        part.contains('，') && part.chars().any(|c| c.is_ascii_digit())
                    });
                    if row.frame.height > 150.0 && text.chars().count() < 40 && lineish {
                        let words: Vec<String> = text
                            .split(", ")
                            .skip(1)
                            .map(|part| {
                                part.chars()
                                    .map(|c| if c.is_ascii_digit() { '9' } else { c })
                                    .collect()
                            })
                            .collect();
                        let words = &words[..words.len().saturating_sub(1)];
                        format!("t{}<{}>", text.chars().count(), words.join("|"))
                    } else if row.frame.height > 150.0 && text.chars().count() < 40 {
                        format!("t{}[{}]", text.chars().count(), parts.join("/"))
                    } else {
                        format!("t{}", text.chars().count())
                    }
                };
                format!("{:.0}+{:.0}{mark}", row.frame.y, row.frame.height)
            })
            .collect();
        println!("step {step}: {} rows: {}", rows.len(), line.join(" "));
        if step < steps {
            mac.scroll(list, scroll)?;
            std::thread::sleep(std::time::Duration::from_millis(900));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn press(_: &str, _: Option<&str>) -> Result<()> {
    anyhow::bail!("only on a Mac")
}

#[cfg(target_os = "macos")]
fn press(label: &str, then: Option<&str>) -> Result<()> {
    use glb_line_reader::ui::Screen;
    let mut mac = glb_line_reader::macos::MacLine::connect()?;
    mac.begin()?;
    let root = mac.read()?;
    let button = root
        .walk()
        .into_iter()
        .find(|n| n.text() == label)
        .map(|n| n.handle)
        .expect("an element with that label");
    println!("actions: {:?}", mac.actions(button)?);
    mac.press(button)?;
    let show = |mac: &mut glb_line_reader::macos::MacLine| {
        let mut windows = Vec::new();
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(400));
            windows = mac.read_other_windows();
            windows.retain(|w| w.frame.width > 5.0);
            if !windows.is_empty() {
                break;
            }
        }
        for window in &windows {
            for node in window.walk() {
                println!(
                    "{} label={:?} value={:?} [{:.0},{:.0} {:.0}x{:.0}] #{}",
                    node.native_role,
                    node.label,
                    node.value,
                    node.frame.x,
                    node.frame.y,
                    node.frame.width,
                    node.frame.height,
                    node.handle
                );
            }
        }
        windows
    };
    let windows = show(&mut mac);
    if let Some(then) = then {
        let item = windows
            .iter()
            .flat_map(|w| w.walk())
            .find(|n| n.text() == then)
            .map(|n| n.handle)
            .expect("an item with that label");
        println!("actions: {:?}", mac.actions(item)?);
        mac.press(item)?;
        println!("--- after {then}");
        show(&mut mac);
        println!("{}", mac.window_state());
    }
    // Leave LINE in front: what opened would close otherwise.
    std::mem::forget(mac);
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn windows(
    _: Option<u16>,
    _: Option<usize>,
    _: u64,
    _: Option<usize>,
    _: Option<String>,
) -> Result<()> {
    anyhow::bail!("only on a Mac")
}

#[cfg(target_os = "macos")]
fn windows(
    key: Option<u16>,
    press: Option<usize>,
    flags: u64,
    set: Option<usize>,
    text: Option<String>,
) -> Result<()> {
    let mut mac = glb_line_reader::macos::MacLine::connect()?;
    if let (Some(field), Some(text)) = (set, text) {
        mac.read_other_windows();
        mac.set_value(field, &text)?;
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if let Some(press) = press {
        use glb_line_reader::ui::Screen;
        mac.read_other_windows();
        mac.press(press)?;
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    if let Some(key) = key {
        mac.key(key, flags, true)?;
        std::thread::sleep(std::time::Duration::from_millis(1200));
    }
    for window in mac.read_other_windows() {
        for node in window.walk() {
            if matches!(node.native_role.as_str(), "AXSheet" | "AXPopUpButton") {
                println!(
                    "  attributes of {}: {:?}",
                    node.native_role,
                    mac.attributes(node.handle)
                );
                for name in [
                    "AXDocument",
                    "AXURL",
                    "AXFilename",
                    "AXIdentifier",
                    "AXHelp",
                ] {
                    println!("  {name}={:?}", mask(&mac.text_of(node.handle, name)));
                }
            }
            if node.role == Role::Other && node.label.is_empty() && node.native_role != "AXSheet" {
                continue;
            }
            println!(
                "{} label={:?} value={:?} [{:.0},{:.0} {:.0}x{:.0}] #{}",
                node.native_role,
                node.label,
                mask(&node.value),
                node.frame.x,
                node.frame.y,
                node.frame.width,
                node.frame.height,
                node.handle
            );
        }
    }
    Ok(())
}
