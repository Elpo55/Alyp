use std::{
    env, fs,
    io::{self, BufRead, Write},
    thread::sleep,
    time::Duration,
};

fn main() -> io::Result<()> {
    let exe = env::current_exe()?;
    let root = exe.parent().unwrap();
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    let log = || {
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(root.join("commands.log"))
    };
    writeln!(log()?, "{}", args.join(" "))?;
    if args.len() >= 2 && args[0] == "-s" {
        args.drain(..2);
    }
    let command = args.iter().map(|s| s.as_str()).collect::<Vec<_>>();
    let keep_open = || -> io::Result<()> {
        std::process::Command::new(&exe).arg("held-pipes").spawn()?;
        Ok(())
    };
    let write = |filename: &str| io::stdout().write_all(&fs::read(root.join(filename))?);
    if root.join("offline").exists()
        && !matches!(command.first(), Some(&"devices") | Some(&"connect"))
    {
        eprintln!("error: device offline");
        std::process::exit(1);
    }
    match command.as_slice() {
        ["held-pipes"] => {
            fs::write(root.join("held"), b"")?;
            for _ in 0..300 {
                if root.join("release").is_file() {
                    break;
                }
                sleep(Duration::from_millis(10));
            }
            fs::write(root.join("released"), b"")?;
        }
        ["command-with-descendant"] => {
            keep_open()?;
            io::stdout().write_all(&[0x4a; 160_000])?;
            io::stderr().write_all(&[b'a'; 128_000])?;
        }
        ["devices"] => {
            if root.join("slow-discovery").is_file() {
                fs::write(root.join("discovering"), [])?;
                sleep(Duration::from_secs(8));
            }
            println!("List of devices attached");
            let state = if root.join("offline").exists() {
                "offline"
            } else {
                "device"
            };
            println!("127.0.0.1:5555\t{state}");
            println!("emulator-5554\t{state}");
            println!("mock:2024\tunauthorized");
            println!("mock:5555\toffline");
        }
        ["connect", name] => println!("connected to {name}"),
        ["exec-out", "cat", "/proc/sys/kernel/random/boot_id"] => {
            println!("4dee901b-3874-4e31-b099-f7680c91ca60")
        }
        ["exec-out", "echo", "alyp"] => println!("alyp"),
        ["exec-out", "screencap", "-p"] => {
            fs::write(root.join("capturing"), b"")?;
            if root.join("delay").exists() {
                sleep(Duration::from_secs(30));
            }
            write("screen.png")?;
        }
        ["exec-out", "screenrecord", ..] => {
            if root.join("inherit").is_file() {
                keep_open()?;
                sleep(Duration::from_secs(8));
            } else if root.join("video.h264").is_file() {
                if root.join("late-video").is_file() {
                    while !root.join("capturing").is_file() {
                        sleep(Duration::from_millis(5));
                    }
                }
                if root.join("unsupported-size").is_file() && command.contains(&"--size") {
                    std::process::exit(1);
                }
                let bytes = fs::read(root.join("video.h264"))?;
                for part in bytes.chunks((bytes.len() / 80).clamp(64, 8192)) {
                    io::stdout().write_all(part)?;
                    io::stdout().flush()?;
                    sleep(Duration::from_millis(6));
                }
            } else if root.join("hang").exists() {
                sleep(Duration::from_secs(60));
            } else {
                std::process::exit(1);
            }
        }
        ["shell", "dumpsys", "window", ..] => {
            let app = if root.join("background").exists() {
                "com.android.launcher"
            } else {
                "com.supercell.brawlstars"
            };
            println!("mCurrentFocus=Window{{u0 {app}/Main}}");
        }
        ["shell", "dumpsys", "input_method"] => println!(
            "mCurrentTextBoxAttribute:\n  packageName=com.supercell.brawlstars\nmInputShown=true"
        ),
        ["shell", "-T", ..] => {
            if root.join("no-bridge").exists() {
                std::process::exit(1);
            }
            println!("READY");
            io::stdout().flush()?;
            if root.join("no-input").is_file() {
                sleep(Duration::from_secs(8));
            }
            for line in io::stdin().lock().lines() {
                writeln!(log()?, "{}", line?)?;
            }
        }
        ["shell", "cmd", "package", "resolve-activity", ..] => {
            println!("com.supercell.brawlstars/Main")
        }
        ["push", ..] => {
            if root.join("slow-push").exists() {
                fs::write(root.join("pushing"), b"")?;
                sleep(Duration::from_secs(8));
            }
        }
        ["shell", "input", ..] | ["shell", "pidof", ..] | ["shell", "am", ..] => {}
        _ => std::process::exit(2),
    }
    Ok(())
}
