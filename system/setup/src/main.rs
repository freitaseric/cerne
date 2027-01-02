//! Installs Cerne on a disk of this computer: a wizard for the system call
//! `InstallDisk`. The kernel decides which disks can be used, and does the work.
#![cfg_attr(target_os = "none", no_std, no_main)]

// It only makes sense on Cerne; this lets the workspace build elsewhere.
#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod disks;
#[cfg(target_os = "none")]
mod wizard;

#[cfg(target_os = "none")]
seiva::app! { id: "setup", title: "Install Cerne", size: (560, 440), content: wizard::screen }
