//! Which monitor is where, with the same names FancyZones uses.

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::*;

use crate::geometry::{Point, Rect};

pub struct Monitor {
    pub handle: usize,
    pub name: String,
    pub instance: String,
    pub work_area: Rect,
}

impl Monitor {
    pub fn vertical(&self) -> bool {
        self.work_area.height() > self.work_area.width()
    }
}

pub fn at(point: Point) -> Option<Monitor> {
    // SAFETY: always returns the nearest monitor with this flag.
    describe(unsafe { MonitorFromPoint(POINT { x: point.x, y: point.y }, MONITOR_DEFAULTTONEAREST) })
}

pub fn by_id(name: &str, instance: &str) -> Option<Monitor> {
    all().into_iter().find(|m| m.name == name && m.instance == instance)
}

pub fn all() -> Vec<Monitor> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut windows_sys::Win32::Foundation::RECT, list: isize) -> i32 {
        // SAFETY: `list` is the vector passed to EnumDisplayMonitors below.
        unsafe { (*(list as *mut Vec<usize>)).push(monitor as usize) };
        1
    }
    let mut handles: Vec<usize> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), &raw mut handles as isize);
    }
    handles.into_iter().filter_map(|h| describe(h as HMONITOR)).collect()
}

fn describe(monitor: HMONITOR) -> Option<Monitor> {
    // SAFETY: both structures carry their sizes; the device name comes from the first call.
    unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, (&raw mut info).cast()) == 0 {
            return None;
        }
        let mut device: DISPLAY_DEVICEW = std::mem::zeroed();
        device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
        EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME);
        let len = device.DeviceID.iter().position(|&c| c == 0).unwrap_or(device.DeviceID.len());
        let (name, instance) = split_device_id(&String::from_utf16_lossy(&device.DeviceID[..len]));
        let work = info.monitorInfo.rcWork;
        Some(Monitor {
            handle: monitor as usize,
            name,
            instance,
            work_area: Rect { left: work.left, top: work.top, right: work.right, bottom: work.bottom },
        })
    }
}

/// `\\?\DISPLAY#IPS0001#5&391e26d7&0&UID41218#{guid}` -> ("IPS0001", "5&391e26d7&0&UID41218").
fn split_device_id(id: &str) -> (String, String) {
    let mut parts = id.split('#').skip(1);
    (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_names_from_a_device_id() {
        let (name, instance) = super::split_device_id(r"\\?\DISPLAY#IPS0001#5&391e26d7&0&UID41218#{e6f07b5f}");
        assert_eq!((name.as_str(), instance.as_str()), ("IPS0001", "5&391e26d7&0&UID41218"));
    }
}
