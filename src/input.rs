use crate::backlight::Backlight;
use crate::terminal::{now_seconds, SharedWriter, TerminalState};
use evdev::{AbsoluteAxisCode, EventSummary, KeyCode};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub struct InputProbe {
    pub touchbars: Vec<String>,
    pub keyboards: Vec<String>,
}

pub fn probe_devices() -> anyhow::Result<InputProbe> {
    let mut touchbars = Vec::new();
    let mut keyboards = Vec::new();
    for (path, device) in evdev::enumerate() {
        let name = device.name().unwrap_or("unnamed input device");
        let description = format!("{name} ({})", path.display());
        if is_touchbar(name, &device) {
            touchbars.push(description);
        } else if is_keyboard(&device, name) {
            keyboards.push(description);
        }
    }
    anyhow::ensure!(!touchbars.is_empty(),
        "Touch Bar evdev device not found; verify the T2 input drivers and /dev/input permissions");
    anyhow::ensure!(!keyboards.is_empty(),
        "no usable physical keyboard evdev device found");
    Ok(InputProbe { touchbars, keyboards })
}

#[derive(Default)]
struct Modifiers {
    shift: HashSet<KeyCode>,
    ctrl: HashSet<KeyCode>,
    alt: HashSet<KeyCode>,
    caps: bool,
}

impl Modifiers {
    fn shift(&self) -> bool { !self.shift.is_empty() }
    fn ctrl(&self) -> bool { !self.ctrl.is_empty() }
    fn alt(&self) -> bool { !self.alt.is_empty() }
}

pub fn spawn_input_manager(
    writer: SharedWriter,
    state: Arc<Mutex<TerminalState>>,
    running: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
    backlight: Backlight,
    width: usize,
    controls_width: usize,
    rescan_seconds: u64,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut active: HashSet<PathBuf> = HashSet::new();
        let (closed_tx, closed_rx) = mpsc::channel::<PathBuf>();
        while running.load(Ordering::Acquire) {
            while let Ok(path) = closed_rx.try_recv() {
                active.remove(&path);
            }
            for (path, device) in evdev::enumerate() {
                if active.contains(&path) { continue; }
                let name = device.name().unwrap_or("").to_string();
                if is_touchbar(&name, &device) {
                    active.insert(path.clone());
                    spawn_touch_thread(path, device, writer.clone(), state.clone(), running.clone(), dirty.clone(),
                        activity.clone(), backlight.clone(), width, controls_width, closed_tx.clone());
                } else if is_keyboard(&device, &name) {
                    active.insert(path.clone());
                    spawn_keyboard_thread(path, device, writer.clone(), state.clone(), running.clone(), dirty.clone(),
                        activity.clone(), backlight.clone(), closed_tx.clone());
                }
            }
            thread::sleep(Duration::from_secs(rescan_seconds.max(1)));
        }
    })
}

fn is_keyboard(device: &evdev::Device, name: &str) -> bool {
    if name.to_ascii_lowercase().contains("touch bar") { return false; }
    device.supported_keys().map_or(false, |keys| {
        keys.contains(KeyCode::KEY_A) && keys.contains(KeyCode::KEY_ENTER) && keys.contains(KeyCode::KEY_SPACE)
    })
}

fn is_touchbar(name: &str, device: &evdev::Device) -> bool {
    name.to_ascii_lowercase().contains("touch bar") && device.supported_absolute_axes().map_or(false, |axes| {
        axes.contains(AbsoluteAxisCode::ABS_MT_POSITION_X) && axes.contains(AbsoluteAxisCode::ABS_MT_POSITION_Y)
    })
}

fn spawn_keyboard_thread(
    path: PathBuf,
    mut device: evdev::Device,
    writer: SharedWriter,
    state: Arc<Mutex<TerminalState>>,
    running: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
    backlight: Backlight,
    closed: Sender<PathBuf>,
) {
    thread::spawn(move || {
        let name = device.name().unwrap_or("keyboard").to_string();
        if let Err(error) = device.grab() {
            eprintln!("keyboard grab warning for {} ({}): {error} (continuing ungrabbed)", name, path.display());
        } else {
            eprintln!("keyboard grab active for {} ({})", name, path.display());
        }
        let mut mods = Modifiers::default();
        while running.load(Ordering::Acquire) {
            let events = match device.fetch_events() {
                Ok(events) => events.collect::<Vec<_>>(),
                Err(_) => break,
            };
            for event in events {
                if let EventSummary::Key(_, key, value) = event.destructure() {
                    update_modifiers(&mut mods, key, value);
                    if value == 1 || value == 2 {
                        if let Some(bytes) = key_bytes(key, &mods, state.lock().parser.screen().application_cursor()) {
                            eprintln!("key input: {:?} -> {:?}", key, bytes);
                            send(&writer, &bytes);
                            activity.store(now_seconds(), Ordering::Relaxed);
                            backlight.wake();
                            dirty.store(true, Ordering::Release);
                        }
                    }
                }
            }
        }
        let _ = closed.send(path);
    });
}

fn update_modifiers(mods: &mut Modifiers, key: KeyCode, value: i32) {
    let pressed = value != 0;
    match key {
        KeyCode::KEY_LEFTSHIFT | KeyCode::KEY_RIGHTSHIFT => set_key(&mut mods.shift, key, pressed),
        KeyCode::KEY_LEFTCTRL | KeyCode::KEY_RIGHTCTRL => set_key(&mut mods.ctrl, key, pressed),
        KeyCode::KEY_LEFTALT | KeyCode::KEY_RIGHTALT => set_key(&mut mods.alt, key, pressed),
        KeyCode::KEY_CAPSLOCK if value == 1 => mods.caps = !mods.caps,
        _ => {}
    }
}

fn set_key(set: &mut HashSet<KeyCode>, key: KeyCode, pressed: bool) {
    if pressed { set.insert(key); } else { set.remove(&key); }
}

fn key_bytes(key: KeyCode, mods: &Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    let special: Option<&[u8]> = match key {
        KeyCode::KEY_ENTER | KeyCode::KEY_KPENTER => Some(b"\r"),
        KeyCode::KEY_BACKSPACE => Some(b"\x7f"),
        KeyCode::KEY_TAB if mods.shift() => Some(b"\x1b[Z"),
        KeyCode::KEY_TAB => Some(b"\t"),
        KeyCode::KEY_ESC => Some(b"\x1b"),
        KeyCode::KEY_UP => Some(if application_cursor { b"\x1bOA" } else { b"\x1b[A" }),
        KeyCode::KEY_DOWN => Some(if application_cursor { b"\x1bOB" } else { b"\x1b[B" }),
        KeyCode::KEY_RIGHT => Some(if application_cursor { b"\x1bOC" } else { b"\x1b[C" }),
        KeyCode::KEY_LEFT => Some(if application_cursor { b"\x1bOD" } else { b"\x1b[D" }),
        KeyCode::KEY_HOME => Some(b"\x1b[H"), KeyCode::KEY_END => Some(b"\x1b[F"),
        KeyCode::KEY_PAGEUP => Some(b"\x1b[5~"), KeyCode::KEY_PAGEDOWN => Some(b"\x1b[6~"),
        KeyCode::KEY_INSERT => Some(b"\x1b[2~"), KeyCode::KEY_DELETE => Some(b"\x1b[3~"),
        KeyCode::KEY_F1 => Some(b"\x1bOP"), KeyCode::KEY_F2 => Some(b"\x1bOQ"),
        KeyCode::KEY_F3 => Some(b"\x1bOR"), KeyCode::KEY_F4 => Some(b"\x1bOS"),
        KeyCode::KEY_F5 => Some(b"\x1b[15~"), KeyCode::KEY_F6 => Some(b"\x1b[17~"),
        KeyCode::KEY_F7 => Some(b"\x1b[18~"), KeyCode::KEY_F8 => Some(b"\x1b[19~"),
        KeyCode::KEY_F9 => Some(b"\x1b[20~"), KeyCode::KEY_F10 => Some(b"\x1b[21~"),
        KeyCode::KEY_F11 => Some(b"\x1b[23~"), KeyCode::KEY_F12 => Some(b"\x1b[24~"),
        _ => None,
    };
    if let Some(bytes) = special { return Some(with_alt(bytes.to_vec(), mods.alt())); }

    let shifted = mods.shift();
    let letter_upper = shifted ^ mods.caps;
    let ch = match key {
        KeyCode::KEY_A => if letter_upper {'A'} else {'a'}, KeyCode::KEY_B => if letter_upper {'B'} else {'b'},
        KeyCode::KEY_C => if letter_upper {'C'} else {'c'}, KeyCode::KEY_D => if letter_upper {'D'} else {'d'},
        KeyCode::KEY_E => if letter_upper {'E'} else {'e'}, KeyCode::KEY_F => if letter_upper {'F'} else {'f'},
        KeyCode::KEY_G => if letter_upper {'G'} else {'g'}, KeyCode::KEY_H => if letter_upper {'H'} else {'h'},
        KeyCode::KEY_I => if letter_upper {'I'} else {'i'}, KeyCode::KEY_J => if letter_upper {'J'} else {'j'},
        KeyCode::KEY_K => if letter_upper {'K'} else {'k'}, KeyCode::KEY_L => if letter_upper {'L'} else {'l'},
        KeyCode::KEY_M => if letter_upper {'M'} else {'m'}, KeyCode::KEY_N => if letter_upper {'N'} else {'n'},
        KeyCode::KEY_O => if letter_upper {'O'} else {'o'}, KeyCode::KEY_P => if letter_upper {'P'} else {'p'},
        KeyCode::KEY_Q => if letter_upper {'Q'} else {'q'}, KeyCode::KEY_R => if letter_upper {'R'} else {'r'},
        KeyCode::KEY_S => if letter_upper {'S'} else {'s'}, KeyCode::KEY_T => if letter_upper {'T'} else {'t'},
        KeyCode::KEY_U => if letter_upper {'U'} else {'u'}, KeyCode::KEY_V => if letter_upper {'V'} else {'v'},
        KeyCode::KEY_W => if letter_upper {'W'} else {'w'}, KeyCode::KEY_X => if letter_upper {'X'} else {'x'},
        KeyCode::KEY_Y => if letter_upper {'Y'} else {'y'}, KeyCode::KEY_Z => if letter_upper {'Z'} else {'z'},
        KeyCode::KEY_1 => if shifted {'!'} else {'1'}, KeyCode::KEY_2 => if shifted {'@'} else {'2'},
        KeyCode::KEY_3 => if shifted {'#'} else {'3'}, KeyCode::KEY_4 => if shifted {'$'} else {'4'},
        KeyCode::KEY_5 => if shifted {'%'} else {'5'}, KeyCode::KEY_6 => if shifted {'^'} else {'6'},
        KeyCode::KEY_7 => if shifted {'&'} else {'7'}, KeyCode::KEY_8 => if shifted {'*'} else {'8'},
        KeyCode::KEY_9 => if shifted {'('} else {'9'}, KeyCode::KEY_0 => if shifted {')'} else {'0'},
        KeyCode::KEY_SPACE => ' ', KeyCode::KEY_MINUS => if shifted {'_'} else {'-'},
        KeyCode::KEY_EQUAL => if shifted {'+'} else {'='}, KeyCode::KEY_LEFTBRACE => if shifted {'{'} else {'['},
        KeyCode::KEY_RIGHTBRACE => if shifted {'}'} else {']'}, KeyCode::KEY_BACKSLASH => if shifted {'|'} else {'\\'},
        KeyCode::KEY_SEMICOLON => if shifted {':'} else {';'}, KeyCode::KEY_APOSTROPHE => if shifted {'"'} else {'\''},
        KeyCode::KEY_GRAVE => if shifted {'~'} else {'`'}, KeyCode::KEY_COMMA => if shifted {'<'} else {','},
        KeyCode::KEY_DOT => if shifted {'>'} else {'.'}, KeyCode::KEY_SLASH => if shifted {'?'} else {'/'},
        _ => return None,
    };

    let mut bytes = if mods.ctrl() {
        match ch.to_ascii_lowercase() {
            'a'..='z' => vec![(ch.to_ascii_lowercase() as u8) - b'a' + 1],
            ' ' => vec![0], '[' => vec![27], '\\' => vec![28], ']' => vec![29], '^' => vec![30], '_' => vec![31],
            _ => ch.to_string().into_bytes(),
        }
    } else { ch.to_string().into_bytes() };
    if mods.alt() { bytes.insert(0, 0x1b); }
    Some(bytes)
}

fn with_alt(mut bytes: Vec<u8>, alt: bool) -> Vec<u8> {
    if alt { bytes.insert(0, 0x1b); }
    bytes
}

fn send(writer: &SharedWriter, bytes: &[u8]) {
    if let Some(writer) = writer.lock().as_mut() {
        let _ = writer.write_all(bytes).and_then(|_| writer.flush());
    }
}

#[derive(Default, Clone, Copy)]
struct Finger {
    start_x: i32,
    x: i32,
    start_y: i32,
    y: i32,
    has_x: bool,
    has_y: bool,
}

fn spawn_touch_thread(
    path: PathBuf,
    mut device: evdev::Device,
    writer: SharedWriter,
    state: Arc<Mutex<TerminalState>>,
    running: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
    backlight: Backlight,
    width: usize,
    controls_width: usize,
    closed: Sender<PathBuf>,
) {
    thread::spawn(move || {
        if let Err(error) = device.grab() {
            eprintln!("Touch Bar input grab failed for {}: {error}", path.display());
            let _ = closed.send(path);
            return;
        }
        let (x_min, x_max, y_min, y_max) = axis_ranges(&device);
        let mut slot: i32 = 0;
        let mut fingers: HashMap<i32, Finger> = HashMap::new();
        while running.load(Ordering::Acquire) {
            let events = match device.fetch_events() {
                Ok(events) => events.collect::<Vec<_>>(),
                Err(_) => break,
            };
            for event in events {
                if let EventSummary::AbsoluteAxis(_, axis, value) = event.destructure() {
                    match axis {
                        AbsoluteAxisCode::ABS_MT_SLOT => slot = value,
                        AbsoluteAxisCode::ABS_MT_TRACKING_ID if value >= 0 => {
                            let entry = fingers.entry(slot).or_default();
                            *entry = Finger::default();
                        }
                        AbsoluteAxisCode::ABS_MT_TRACKING_ID => {
                            if let Some(finger) = fingers.remove(&slot) {
                                let Some((end, start, min, max)) =
                                    logical_touch_axis(finger, x_min, x_max, y_min, y_max)
                                else { continue; };
                                let x = normalize(end, min, max, width as i32);
                                let start_x = normalize(start, min, max, width as i32);
                                handle_touch(x, start_x, width, controls_width, &writer, &state);
                                activity.store(now_seconds(), Ordering::Relaxed);
                                backlight.wake();
                                dirty.store(true, Ordering::Release);
                            }
                        }
                        AbsoluteAxisCode::ABS_MT_POSITION_X => {
                            let entry = fingers.entry(slot).or_default();
                            if !entry.has_x { entry.start_x = value; entry.has_x = true; }
                            entry.x = value;
                        },
                        AbsoluteAxisCode::ABS_MT_POSITION_Y => {
                            let entry = fingers.entry(slot).or_default();
                            if !entry.has_y { entry.start_y = value; entry.has_y = true; }
                            entry.y = value;
                        },
                        _ => {}
                    }
                }
            }
        }
        let _ = closed.send(path);
    });
}


fn logical_touch_axis(
    finger: Finger,
    x_min: i32,
    x_max: i32,
    y_min: i32,
    y_max: i32,
) -> Option<(i32, i32, i32, i32)> {
    let x_span = (x_max as i64 - x_min as i64).abs();
    let y_span = (y_max as i64 - y_min as i64).abs();
    if x_span >= y_span && finger.has_x {
        Some((finger.x, finger.start_x, x_min, x_max))
    } else if finger.has_y {
        Some((finger.y, finger.start_y, y_min, y_max))
    } else if finger.has_x {
        Some((finger.x, finger.start_x, x_min, x_max))
    } else {
        None
    }
}

fn axis_ranges(device: &evdev::Device) -> (i32, i32, i32, i32) {
    let mut values = (0, 2170, 0, 60);
    if let Ok(info) = device.get_absinfo() {
        for (axis, abs) in info {
            match axis {
                AbsoluteAxisCode::ABS_MT_POSITION_X => { values.0 = abs.minimum(); values.1 = abs.maximum(); }
                AbsoluteAxisCode::ABS_MT_POSITION_Y => { values.2 = abs.minimum(); values.3 = abs.maximum(); }
                _ => {}
            }
        }
    }
    values
}

fn normalize(value: i32, min: i32, max: i32, output: i32) -> i32 {
    if max <= min { return value.clamp(0, output); }
    (((value - min) as i64 * output as i64) / (max - min) as i64).clamp(0, output as i64) as i32
}

fn handle_touch(x: i32, start_x: i32, width: usize, controls_width: usize,
                writer: &SharedWriter, state: &Arc<Mutex<TerminalState>>) {
    let controls = controls_width.min(width / 3);
    let control_start = width.saturating_sub(controls) as i32;
    if x < control_start {
        let delta = x - start_x;
        let mut st = state.lock();
        if delta > 80 { st.scroll_up(); }
        else if delta < -80 { st.scroll_down(); }
        else { st.follow_cursor(); }
        return;
    }
    let segment = (controls / 6).max(1) as i32;
    match ((x - control_start) / segment).clamp(0, 5) {
        0 => state.lock().scroll_up(),
        1 => state.lock().scroll_down(),
        2 => state.lock().follow_cursor(),
        3 => send(writer, b"\x1b"),
        4 => send(writer, b"\r"),
        _ => send(writer, &[3]),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_clamps_and_scales() {
        assert_eq!(normalize(0, 0, 100, 1000), 0);
        assert_eq!(normalize(50, 0, 100, 1000), 500);
        assert_eq!(normalize(120, 0, 100, 1000), 1000);
    }

    #[test]
    fn ctrl_c_is_etx() {
        let mut mods = Modifiers::default();
        mods.ctrl.insert(KeyCode::KEY_LEFTCTRL);
        assert_eq!(key_bytes(KeyCode::KEY_C, &mods, false), Some(vec![3]));
    }

    #[test]
    fn application_cursor_sequence_is_supported() {
        assert_eq!(key_bytes(KeyCode::KEY_UP, &Modifiers::default(), true), Some(b"\x1bOA".to_vec()));
    }

    #[test]
    fn wider_touch_axis_is_selected() {
        let finger = Finger {
            start_x: 10,
            x: 100,
            start_y: 2,
            y: 9,
            has_x: true,
            has_y: true,
        };
        assert_eq!(logical_touch_axis(finger, 0, 2170, 0, 60), Some((100, 10, 0, 2170)));
        assert_eq!(logical_touch_axis(finger, 0, 60, 0, 2170), Some((9, 2, 0, 2170)));
    }
}
