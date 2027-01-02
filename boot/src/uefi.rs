//! The few parts of the UEFI interface that the loader uses. Names and order
//! are those of the specification; what is not used is only counted.
use core::ffi::c_void;

pub type Handle = *mut c_void;
pub type Status = usize;
const ERROR: usize = 1 << 63;
pub const LOAD_ERROR: Status = ERROR | 1;
pub fn failed(status: Status) -> bool {
    status & ERROR != 0
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);
pub const LOADED_IMAGE: Guid = Guid(0x5B1B31A1, 0x9562, 0x11D2, [0x8E, 0x3F, 0, 0xA0, 0xC9, 0x69, 0x72, 0x3B]);
pub const DEVICE_PATH: Guid = Guid(0x09576E91, 0x6D3F, 0x11D2, [0x8E, 0x39, 0, 0xA0, 0xC9, 0x69, 0x72, 0x3B]);
pub const FILE_SYSTEM: Guid = Guid(0x964E5B22, 0x6459, 0x11D2, [0x8E, 0x39, 0, 0xA0, 0xC9, 0x69, 0x72, 0x3B]);
pub const GRAPHICS: Guid = Guid(0x9042A9DE, 0x23DC, 0x4A38, [0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A]);
pub const ACPI_2: Guid = Guid(0x8868E871, 0xE4F1, 0x11D3, [0xBC, 0x22, 0, 0x80, 0xC7, 0x3C, 0x88, 0x81]);
pub const ACPI_1: Guid = Guid(0xEB9D2D30, 0x2D88, 0x11D3, [0x9A, 0x16, 0, 0x90, 0x27, 0x3F, 0xC1, 0x4D]);

#[repr(C)]
pub struct SystemTable {
    _header: [u64; 3],
    _vendor: [usize; 3],
    pub con_in: *mut TextInput,
    _con_out_handle: Handle,
    pub con_out: *mut TextOutput,
    _std_err: [usize; 2],
    _runtime: usize,
    pub boot: *mut BootServices,
    pub table_count: usize,
    pub tables: *const ConfigurationTable,
}

#[repr(C)]
pub struct ConfigurationTable {
    pub guid: Guid,
    pub address: u64,
}

#[repr(C)]
pub struct TextInput {
    _functions: [usize; 2],
    pub key_pressed: Handle,
}

#[repr(C)]
pub struct TextOutput {
    _reset: usize,
    pub output: unsafe extern "efiapi" fn(*mut Self, *const u16) -> Status,
}

pub const ANY_PAGES_BELOW: u32 = 1;
pub const LOADER_CODE: u32 = 1;
pub const LOADER_DATA: u32 = 2;

#[repr(C)]
pub struct BootServices {
    _header: [u64; 3],
    _tpl: [usize; 2],
    pub allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status,
    _free_pages: usize,
    /// (size, map, key, size of a descriptor, version)
    pub get_memory_map: unsafe extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> Status,
    _pool: [usize; 2],
    _events: [usize; 2],
    pub wait_for_event: unsafe extern "efiapi" fn(usize, *const Handle, *mut usize) -> Status,
    _more_events: [usize; 3],
    _install: [usize; 3],
    pub handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    _locate: [usize; 4],
    _configuration: usize,
    _images: [usize; 2],
    pub exit: unsafe extern "efiapi" fn(Handle, Status, usize, *const u16) -> Status,
    _unload_image: usize,
    pub exit_boot_services: unsafe extern "efiapi" fn(Handle, usize) -> Status,
    _count: usize,
    pub stall: unsafe extern "efiapi" fn(usize) -> Status,
    pub set_watchdog_timer: unsafe extern "efiapi" fn(usize, u64, usize, *const u16) -> Status,
    _drivers: [usize; 2],
    _protocols: [usize; 5],
    pub locate_protocol: unsafe extern "efiapi" fn(*const Guid, *const c_void, *mut *mut c_void) -> Status,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryDescriptor {
    pub kind: u32,
    pub start: u64,
    _virtual: u64,
    pub pages: u64,
}
impl MemoryDescriptor {
    /// RAM that belongs to us once boot services have ended
    pub fn is_usable(&self) -> bool {
        matches!(self.kind, 1..=4 | 7)
    }
}

#[repr(C)]
pub struct LoadedImage {
    _revision: u64,
    _parent: Handle,
    _system: usize,
    pub device: Handle,
}

/// A device path is a row of these; the last one has the type `END`.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct PathNode {
    /// Type and subtype
    pub kind: [u8; 2],
    pub length: u16,
}
pub const END: u8 = 0x7F;
pub const PARTITION: [u8; 2] = [4, 1];

/// What follows a `PathNode` of the kind `PARTITION`
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct PartitionNode {
    _number: u32,
    _place: [u64; 2],
    pub id: [u8; 16],
    _format: u8,
    /// 2: `id` is that of a GUID partition table.
    pub id_kind: u8,
}

#[repr(C)]
pub struct FileSystem {
    _revision: u64,
    pub open_volume: unsafe extern "efiapi" fn(*mut Self, *mut *mut File) -> Status,
}

#[repr(C)]
pub struct File {
    _revision: u64,
    pub open: unsafe extern "efiapi" fn(*mut Self, *mut *mut File, *const u16, u64, u64) -> Status,
    _close: [usize; 2],
    pub read: unsafe extern "efiapi" fn(*mut Self, *mut usize, *mut u8) -> Status,
    _write: usize,
    pub position: unsafe extern "efiapi" fn(*mut Self, *mut u64) -> Status,
    pub set_position: unsafe extern "efiapi" fn(*mut Self, u64) -> Status,
}
pub const READ: u64 = 1;

/// What reading a directory gives, one at a time
#[repr(C)]
pub struct FileInfo {
    _sizes: [u64; 3],
    _times: [u64; 6],
    pub attributes: u64,
    pub name: [u16; 256],
}
pub const DIRECTORY: u64 = 0x10;

#[repr(C)]
pub struct Graphics {
    pub query_mode: unsafe extern "efiapi" fn(*mut Self, u32, *mut usize, *mut *const ModeInfo) -> Status,
    pub set_mode: unsafe extern "efiapi" fn(*mut Self, u32) -> Status,
    _blt: usize,
    pub mode: *const Mode,
}
#[repr(C)]
pub struct Mode {
    pub count: u32,
    pub current: u32,
    pub info: *const ModeInfo,
    _info_size: usize,
    pub framebuffer: u64,
    pub framebuffer_size: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModeInfo {
    _version: u32,
    pub width: u32,
    pub height: u32,
    /// 1: blue, green, red, unused. 2: see `masks`
    pub format: u32,
    pub masks: [u32; 4],
    pub stride: u32,
}
