use anyhow::{anyhow, Context, Result};
use libc::{c_char, c_int, c_void};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr;

const DRM_MODE_CONNECTED: u32 = 1;
const DRM_IOCTL_MODE_CREATE_DUMB: libc::c_ulong = 0xC02064B2;
const DRM_IOCTL_MODE_MAP_DUMB: libc::c_ulong = 0xC01064B3;
const DRM_IOCTL_MODE_DESTROY_DUMB: libc::c_ulong = 0xC00464B4;

#[repr(C)]
pub struct DrmModeRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
    count_connectors: c_int,
    connectors: *mut u32,
    count_encoders: c_int,
    encoders: *mut u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DrmModeModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    type_: u32,
    name: [c_char; 32],
}

#[repr(C)]
pub struct DrmModeConnector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    count_modes: c_int,
    modes: *mut DrmModeModeInfo,
    count_props: c_int,
    props: *mut u32,
    prop_values: *mut u64,
    count_encoders: c_int,
    encoders: *mut u32,
}

#[repr(C)]
pub struct DrmModeEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DrmModeCrtc {
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mode_valid: c_int,
    mode: DrmModeModeInfo,
    gamma_size: c_int,
}

#[repr(C)]
struct DrmModeCreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
struct DrmModeMapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
struct DrmModeDestroyDumb {
    handle: u32,
}

#[link(name = "drm")]
extern "C" {
    fn drmSetMaster(fd: c_int) -> c_int;
    fn drmDropMaster(fd: c_int) -> c_int;
    fn drmModeGetResources(fd: c_int) -> *mut DrmModeRes;
    fn drmModeFreeResources(res: *mut DrmModeRes);
    fn drmModeGetConnector(fd: c_int, connector_id: u32) -> *mut DrmModeConnector;
    fn drmModeFreeConnector(connector: *mut DrmModeConnector);
    fn drmModeGetEncoder(fd: c_int, encoder_id: u32) -> *mut DrmModeEncoder;
    fn drmModeFreeEncoder(encoder: *mut DrmModeEncoder);
    fn drmModeGetCrtc(fd: c_int, crtc_id: u32) -> *mut DrmModeCrtc;
    fn drmModeFreeCrtc(crtc: *mut DrmModeCrtc);
    fn drmModeAddFB(fd: c_int, width: u32, height: u32, depth: u8, bpp: u8, pitch: u32,
        bo_handle: u32, buf_id: *mut u32) -> c_int;
    fn drmModeRmFB(fd: c_int, buffer_id: u32) -> c_int;
    fn drmModeSetCrtc(fd: c_int, crtc_id: u32, buffer_id: u32, x: u32, y: u32,
        connectors: *const u32, count: c_int, mode: *const DrmModeModeInfo) -> c_int;
    fn drmModeDirtyFB(fd: c_int, buffer_id: u32, clips: *const c_void, num_clips: u32) -> c_int;
}

#[derive(Clone, Copy)]
struct Selection {
    connector_id: u32,
    crtc_id: u32,
    mode: DrmModeModeInfo,
}

pub struct DrmDisplay {
    file: File,
    card_path: PathBuf,
    connector_id: u32,
    crtc_id: u32,
    old_crtc: Option<DrmModeCrtc>,
    mode: DrmModeModeInfo,
    handle: u32,
    pitch: usize,
    size: usize,
    fb_id: u32,
    map_ptr: *mut u8,
    pub width: usize,
    pub height: usize,
    pub canvas: Vec<u32>,
}

unsafe impl Send for DrmDisplay {}

impl DrmDisplay {
    pub fn open() -> Result<Self> {
        let mut cards = drm_cards();
        cards.sort();
        let mut errors = Vec::new();
        for card in cards {
            match Self::open_card(&card) {
                Ok(display) => return Ok(display),
                Err(error) => errors.push(format!("{}: {error:#}", card.display())),
            }
        }
        Err(anyhow!("Touch Bar DRM display not found. Probed: {}", errors.join(" | ")))
    }

    fn open_card(path: &Path) -> Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let fd = file.as_raw_fd();
        unsafe {
            if drmSetMaster(fd) != 0 {
                return Err(anyhow!("could not become DRM master"));
            }
        }
        let selection = unsafe { select_touchbar(fd) }
            .ok_or_else(|| anyhow!("no connected ~60px-high Touch Bar connector"))?;

        let physical_w = selection.mode.hdisplay as u32;
        let physical_h = selection.mode.vdisplay as u32;
        let logical_w = physical_w.max(physical_h) as usize;
        let logical_h = physical_w.min(physical_h) as usize;
        anyhow::ensure!(logical_h <= 120 && logical_w >= 1000,
            "connector mode {}x{} does not look like a Touch Bar", physical_w, physical_h);

        let old_crtc = unsafe {
            let ptr = drmModeGetCrtc(fd, selection.crtc_id);
            if ptr.is_null() { None } else {
                let value = *ptr;
                drmModeFreeCrtc(ptr);
                Some(value)
            }
        };

        let mut create = DrmModeCreateDumb {
            height: physical_h,
            width: physical_w,
            bpp: 32,
            flags: 0,
            handle: 0,
            pitch: 0,
            size: 0,
        };
        if unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &mut create) } < 0 {
            unsafe { drmDropMaster(fd); }
            return Err(std::io::Error::last_os_error()).context("CREATE_DUMB failed");
        }

        let mut map_req = DrmModeMapDumb { handle: create.handle, pad: 0, offset: 0 };
        if unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mut map_req) } < 0 {
            unsafe { destroy_dumb(fd, create.handle); drmDropMaster(fd); }
            return Err(std::io::Error::last_os_error()).context("MAP_DUMB ioctl failed");
        }
        let map_ptr = unsafe {
            libc::mmap(ptr::null_mut(), create.size as usize, libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED, fd, map_req.offset as libc::off_t)
        } as *mut u8;
        if map_ptr == libc::MAP_FAILED as *mut u8 {
            unsafe { destroy_dumb(fd, create.handle); drmDropMaster(fd); }
            return Err(std::io::Error::last_os_error()).context("mmap failed");
        }

        let mut fb_id = 0_u32;
        if unsafe { drmModeAddFB(fd, physical_w, physical_h, 24, 32, create.pitch, create.handle, &mut fb_id) } != 0 {
            unsafe {
                libc::munmap(map_ptr.cast(), create.size as usize);
                destroy_dumb(fd, create.handle);
                drmDropMaster(fd);
            }
            return Err(std::io::Error::last_os_error()).context("drmModeAddFB failed");
        }

        let connector = [selection.connector_id];
        if unsafe { drmModeSetCrtc(fd, selection.crtc_id, fb_id, 0, 0, connector.as_ptr(), 1, &selection.mode) } != 0 {
            unsafe {
                drmModeRmFB(fd, fb_id);
                libc::munmap(map_ptr.cast(), create.size as usize);
                destroy_dumb(fd, create.handle);
                drmDropMaster(fd);
            }
            return Err(std::io::Error::last_os_error()).context("drmModeSetCrtc failed");
        }

        Ok(Self {
            file,
            card_path: path.to_path_buf(),
            connector_id: selection.connector_id,
            crtc_id: selection.crtc_id,
            old_crtc,
            mode: selection.mode,
            handle: create.handle,
            pitch: create.pitch as usize,
            size: create.size as usize,
            fb_id,
            map_ptr,
            width: logical_w,
            height: logical_h,
            canvas: vec![0; logical_w * logical_h],
        })
    }

    pub fn card_path(&self) -> &Path { &self.card_path }

    pub fn flush(&mut self) -> Result<()> {
        let physical_w = self.mode.hdisplay as usize;
        let physical_h = self.mode.vdisplay as usize;
        unsafe {
            for y in 0..self.height {
                for x in 0..self.width {
                    let (px, py) = if physical_w >= physical_h {
                        (x, y)
                    } else {
                        (self.height - 1 - y, x)
                    };
                    if px >= physical_w || py >= physical_h { continue; }
                    let offset = py * self.pitch + px * 4;
                    if offset + 3 >= self.size { continue; }
                    let pixel = self.canvas[y * self.width + x];
                    *self.map_ptr.add(offset) = (pixel & 0xff) as u8;
                    *self.map_ptr.add(offset + 1) = ((pixel >> 8) & 0xff) as u8;
                    *self.map_ptr.add(offset + 2) = ((pixel >> 16) & 0xff) as u8;
                    *self.map_ptr.add(offset + 3) = 0xff;
                }
            }
            if drmModeDirtyFB(self.file.as_raw_fd(), self.fb_id, ptr::null(), 0) != 0 {
                let error = std::io::Error::last_os_error();
                if !matches!(error.raw_os_error(),
                    Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::EOPNOTSUPP)) {
                    return Err(error).context("drmModeDirtyFB failed");
                }
            }
        }
        Ok(())
    }
}

impl Drop for DrmDisplay {
    fn drop(&mut self) {
        let fd = self.file.as_raw_fd();
        unsafe {
            if let Some(old) = self.old_crtc {
                if old.mode_valid != 0 {
                    let connector = [self.connector_id];
                    let _ = drmModeSetCrtc(fd, old.crtc_id, old.buffer_id, old.x, old.y,
                        connector.as_ptr(), 1, &old.mode);
                } else {
                    let _ = drmModeSetCrtc(fd, self.crtc_id, 0, 0, 0,
                        ptr::null(), 0, ptr::null());
                }
            } else {
                let _ = drmModeSetCrtc(fd, self.crtc_id, 0, 0, 0,
                    ptr::null(), 0, ptr::null());
            }
            let _ = drmModeRmFB(fd, self.fb_id);
            let _ = libc::munmap(self.map_ptr.cast(), self.size);
            destroy_dumb(fd, self.handle);
            let _ = drmDropMaster(fd);
        }
    }
}

fn drm_cards() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir("/dev/dri") else { return Vec::new(); };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).map_or(false, |name| {
            let Some(number) = name.strip_prefix("card") else { return false; };
            !number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit())
        }))
        .collect()
}

unsafe fn select_touchbar(fd: c_int) -> Option<Selection> {
    let resources_ptr = drmModeGetResources(fd);
    if resources_ptr.is_null() { return None; }
    let resources = &*resources_ptr;
    let connector_ids: &[u32] = if resources.count_connectors > 0 && !resources.connectors.is_null() {
        std::slice::from_raw_parts(resources.connectors, resources.count_connectors as usize)
    } else { &[] };
    let crtc_ids: &[u32] = if resources.count_crtcs > 0 && !resources.crtcs.is_null() {
        std::slice::from_raw_parts(resources.crtcs, resources.count_crtcs as usize)
    } else { &[] };
    let mut best: Option<(u64, Selection)> = None;

    for &connector_id in connector_ids {
        let connector_ptr = drmModeGetConnector(fd, connector_id);
        if connector_ptr.is_null() { continue; }
        let connector = &*connector_ptr;
        if connector.connection == DRM_MODE_CONNECTED && connector.count_modes > 0 && !connector.modes.is_null() {
            let modes = std::slice::from_raw_parts(connector.modes, connector.count_modes as usize);
            for &mode in modes {
                let w = mode.hdisplay as u32;
                let h = mode.vdisplay as u32;
                let short = w.min(h);
                let long = w.max(h);
                if short <= 120 && long >= 1000 {
                    if let Some(crtc_id) = select_crtc(fd, connector, crtc_ids) {
                        let score = (long as u64) * 10_000 + (120 - short) as u64;
                        let selection = Selection { connector_id, crtc_id, mode };
                        if best.map_or(true, |(old_score, _)| score > old_score) {
                            best = Some((score, selection));
                        }
                    }
                }
            }
        }
        drmModeFreeConnector(connector_ptr);
    }
    drmModeFreeResources(resources_ptr);
    best.map(|(_, selection)| selection)
}

unsafe fn select_crtc(fd: c_int, connector: &DrmModeConnector, crtc_ids: &[u32]) -> Option<u32> {
    let mut encoder_ids = Vec::new();
    if connector.encoder_id != 0 { encoder_ids.push(connector.encoder_id); }
    if connector.count_encoders > 0 && !connector.encoders.is_null() {
        encoder_ids.extend_from_slice(std::slice::from_raw_parts(connector.encoders, connector.count_encoders as usize));
    }
    encoder_ids.sort_unstable();
    encoder_ids.dedup();
    for encoder_id in encoder_ids {
        let encoder_ptr = drmModeGetEncoder(fd, encoder_id);
        if encoder_ptr.is_null() { continue; }
        let encoder = &*encoder_ptr;
        let result = if encoder.crtc_id != 0 {
            Some(encoder.crtc_id)
        } else {
            crtc_ids.iter().enumerate()
                .find(|(index, _)| *index < u32::BITS as usize
                    && encoder.possible_crtcs & (1_u32 << *index) != 0)
                .map(|(_, id)| *id)
        };
        drmModeFreeEncoder(encoder_ptr);
        if result.is_some() { return result; }
    }
    None
}

unsafe fn destroy_dumb(fd: c_int, handle: u32) {
    let mut destroy = DrmModeDestroyDumb { handle };
    let _ = libc::ioctl(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &mut destroy);
}
