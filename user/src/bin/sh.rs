//! A minimal shell, enough to try the kernel by hand over the serial console.
#![no_std]
#![no_main]
use user::*;

entry!(main);

const HELP: &str = "\
ls [dir]          list a directory
cat <file>        print a file (try /sys/tasks, /sys/memory, /sys/devices)
write <file> <text>
rm <path>         remove a file or an empty directory
mkdir <dir>
mv <from> <to>    rename or move; replaces a file called <to>
info <path>       size, time of the last change, space on its disk
kill <pid|name>   end a process; drivers are restarted
<program> [args]  run a program from /bin; end with & to not wait for it
clear             empty the screen
exit              leave the shell";

fn main(_: &str) -> i64 {
    println!("Cerne shell. Type 'help' for commands.");
    let mut buf = [0; 256];
    loop {
        print!("> ");
        let line = match read_line(&mut buf) {
            Ok(l) => l.trim(),
            Err(e) => {
                println!("cannot read input: {e:?}");
                return 1;
            }
        };
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let result = match command {
            "" => Ok(()),
            "exit" => return 0,
            "clear" => {
                print!("\x0c");
                Ok(())
            }
            "help" => {
                println!("{HELP}");
                Ok(())
            }
            "ls" => list(if rest.is_empty() { "/" } else { rest }),
            "cat" => cat(rest),
            "write" => write_file(rest),
            "rm" => unlink(rest),
            "mkdir" => mkdir(rest),
            "mv" => rest.split_once(' ').ok_or(Errno::Invalid).and_then(|(from, to)| rename(from, to.trim())),
            "info" => info(rest),
            "kill" => rest.parse().or_else(|_| find(rest)).and_then(kill),
            _ => run(command, rest),
        };
        if let Err(e) = result {
            println!("{command}: {e:?}");
        }
    }
}

/// The newest process with this name
fn find(name: &str) -> Result<u64> {
    let tasks = read_text("/sys/tasks")?;
    let mut rows = tasks.lines().rev().filter(|l| l.split_whitespace().last() == Some(name));
    rows.find_map(|l| l.split_whitespace().next()?.parse().ok()).ok_or(Errno::NotFound)
}

/// The console delivers raw keys, so echo and backspace are handled here.
fn read_line(buf: &mut [u8]) -> Result<&str> {
    let mut len = 0;
    loop {
        let mut key = [0];
        if read(0, &mut key)? == 0 {
            return Err(Errno::PeerGone); // the terminal was closed
        }
        match key[0] {
            b'\r' | b'\n' => {
                println!();
                return core::str::from_utf8(&buf[..len]).map_err(|_| Errno::Invalid);
            }
            8 | 127 if len > 0 => {
                // A character can take several bytes.
                while len > 1 && buf[len - 1] & 0xC0 == 0x80 {
                    len -= 1;
                }
                len -= 1;
                print!("\x08 \x08");
            }
            c @ (32..=126 | 128..) if len < buf.len() => {
                buf[len] = c;
                len += 1;
                write_all(1, &key)?;
            }
            _ => {}
        }
    }
}

fn list(path: &str) -> Result<()> {
    let fd = open(path, O_READ)?;
    let result = (|| {
        while let Some(e) = read_dir(fd)? {
            let name = core::str::from_utf8(&e.name[..e.name_len as usize]).unwrap_or("?");
            println!("{:>9}  {name}{}", e.size, if e.is_dir != 0 { "/" } else { "" });
        }
        Ok(())
    })();
    close(fd)?;
    result
}

fn info(path: &str) -> Result<()> {
    let (file, disk) = (file_info(path)?, disk_info(path)?);
    println!("size {} modified {} directory {}", file.size, file.modified, file.is_dir);
    println!("disk total {} free {}", disk.total, disk.free);
    Ok(())
}

fn cat(path: &str) -> Result<()> {
    let fd = open(path, O_READ)?;
    let mut buf = [0; 1024];
    let result = loop {
        match read(fd, &mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => write_all(1, &buf[..n])?,
            Err(e) => break Err(e),
        }
    };
    close(fd)?;
    result
}

fn write_file(rest: &str) -> Result<()> {
    let (path, text) = rest.split_once(' ').ok_or(Errno::Invalid)?;
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC)?;
    let result = write_all(fd, text.as_bytes()).and_then(|_| write_all(fd, b"\n"));
    close(fd)?;
    result
}

fn run(command: &str, args: &str) -> Result<()> {
    let (args, background) = match args.strip_suffix('&') {
        Some(a) => (a.trim(), true),
        None => (args, false),
    };
    let mut path = [0; 64];
    let len = 5 + command.len();
    path.get_mut(..5).ok_or(Errno::TooBig)?.copy_from_slice(b"/bin/");
    path.get_mut(5..len).ok_or(Errno::TooBig)?.copy_from_slice(command.as_bytes());
    let path = if command.starts_with('/') { command } else { core::str::from_utf8(&path[..len]).unwrap() };
    let pid = spawn(path, args)?;
    if background {
        println!("started pid {pid}");
        return Ok(());
    }
    let (_, code) = wait(pid)?;
    if code != 0 {
        println!("exit code {code}");
    }
    Ok(())
}
