use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Backlight {
    base: Option<PathBuf>,
    normal: i32,
}

impl Backlight {
    pub fn discover(normal: i32) -> Self {
        let preferred = PathBuf::from("/sys/class/backlight/appletb_backlight");
        if preferred.exists() {
            return Self { base: Some(preferred), normal };
        }
        let base = std::fs::read_dir("/sys/class/backlight")
            .ok()
            .and_then(|entries| {
                entries.flatten()
                    .map(|e| e.path())
                    .find(|p| p.file_name().and_then(|n| n.to_str()).map_or(false, |n| n.contains("appletb")))
            });
        Self { base, normal }
    }

    pub fn wake(&self) {
        self.set(self.normal.max(1));
    }

    pub fn dim(&self) {
        self.set(1);
    }

    pub fn off(&self) {
        if let Some(base) = &self.base {
            let _ = std::fs::write(base.join("brightness"), "0\n");
            let _ = std::fs::write(base.join("bl_power"), "4\n");
        }
    }

    fn set(&self, value: i32) {
        if let Some(base) = &self.base {
            let _ = std::fs::write(base.join("bl_power"), "0\n");
            let max = read_i32(&base.join("max_brightness")).unwrap_or(value.max(1));
            let level = value.clamp(1, max.max(1));
            let _ = std::fs::write(base.join("brightness"), format!("{level}\n"));
        }
    }
}

fn read_i32(path: &Path) -> Option<i32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}
