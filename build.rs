use std::{env, io, path::PathBuf, process::Command};

fn run(command: &mut Command) -> io::Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{command:?} exited with {status}"
        )))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("aarch64")
    {
        return Ok(());
    }

    let sources = [
        "src/mac_status.m",
        "src/mac_status/notifications.m",
        "src/dashboard/app_icons.m",
    ];
    for path in sources.into_iter().chain(["src/mac_status/bridge.h"]) {
        println!("cargo:rerun-if-changed={path}");
    }
    for name in ["MACOSX_DEPLOYMENT_TARGET", "DEVELOPER_DIR", "SDKROOT"] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let target = env::var("TARGET")?;
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let deployment =
        Command::new(env::var_os("RUSTC").ok_or_else(|| io::Error::other("missing RUSTC"))?)
            .args(["--print", "deployment-target", "--target", &target])
            .output()?;
    if !deployment.status.success() {
        return Err(
            io::Error::other(String::from_utf8_lossy(&deployment.stderr).into_owned()).into(),
        );
    }
    let deployment = std::str::from_utf8(&deployment.stdout)?
        .trim()
        .strip_prefix("MACOSX_DEPLOYMENT_TARGET=")
        .ok_or_else(|| io::Error::other("rustc did not report the macOS deployment target"))?;

    let objects = [
        out.join("mac_status.o"),
        out.join("mac_notifications.o"),
        out.join("app_icons.o"),
    ];
    for (source, object) in sources.into_iter().zip(&objects) {
        run(Command::new("xcrun")
            .args(["--sdk", "macosx", "clang", "-arch", "arm64"])
            .arg(format!("-mmacosx-version-min={deployment}"))
            .args([
                "-fobjc-arc",
                "-fvisibility=hidden",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Wunguarded-availability",
                "-c",
                source,
                "-o",
            ])
            .arg(object))?;
    }
    run(Command::new("xcrun")
        .args(["--sdk", "macosx", "libtool", "-static", "-o"])
        .arg(out.join("libmactivity_mac_status.a"))
        .args(objects))?;
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=mactivity_mac_status");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=dylib=objc");
    for framework in ["ServiceManagement", "UserNotifications"] {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,{framework}");
    }
    Ok(())
}
