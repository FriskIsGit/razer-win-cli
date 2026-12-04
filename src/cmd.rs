use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs::{create_dir_all, read_dir, read_to_string, remove_file, write};
use std::path::PathBuf;
use hidapi::HidApi;
use razer_hid::{Device, DeviceDef, Registry, TransportError, RAZER_VID};
use razer_hid::commands::dpi::DpiStage;
use razer_hid::commands::lighting::Rgb;
use razer_hid::commands::{NOSTORE, VARSTORE};
use razer_hid::commands::info::mode;
use serde::{Deserialize, Serialize};
use crate::{parse_hex_to_u8, parse_hex_to_u16, ProfileSettings, DpiSettings, Effect, ZoneSettings, Profile };

/// Auto-detect the single connected Razer device. Returns an error if zero or
/// more than one registry-known device is attached.
pub fn auto_detect_pid(api: &HidApi, registry: &Registry) -> Result<u16, String> {
    let (pids, razer_pid) = unique_razer_pids(api, registry);
    match pids.len() {
        0 => {
            if let Some(pid) = razer_pid {
                Err(format!("Razer device connected but PID {pid:#06x} is not supported."))
            } else {
                Err("no Razer device connected. See if any HID-compliant mice are visible in device manager".into())
            }
        },
        1 => Ok(pids[0]),
        _ => {
            let list = format_pid_list(&pids);
            Err(format!("multiple Razer devices connected ({list}). Use --pid to select one."))
        }
    }
}

/// Returns unique supported product IDs and the PID of the last Razer device found.
/// This PID is included for debugging purposes and may be unsupported.
fn unique_razer_pids(api: &HidApi, registry: &Registry) -> (Vec<u16>, Option<u16>) {
    let mut razer_pid = None;
    let mut unique_pids = HashSet::new();
    for info in api.device_list() {
        let product_id = info.product_id();
        if info.vendor_id() != RAZER_VID {
            continue
        }
        razer_pid = Some(product_id);
        if registry.find_by_pid(product_id).is_some() {
            unique_pids.insert(product_id);
        }
    }
    let pids: Vec<u16> = unique_pids.into_iter().collect();
    (pids, razer_pid)
}

fn format_pid_list(pids: &Vec<u16>) -> String {
    let mut list = String::new();
    let mut first = true;
    for p in pids {
        if !first {
            list.push_str(", ");
        }
        first = false;
        list.push_str(&format!("{p:#06x}"));
    }
    list
}

// =========================================================================
// Commands
// =========================================================================

pub fn cmd_list(api: &HidApi, registry: &Registry) {
    let (pids, razer_pid) = unique_razer_pids(api, registry);

    if pids.is_empty() {
        if let Some(pid) = razer_pid {
            println!("Razer device connected but PID {pid:#06x} is not supported.")
        } else {
            println!("no Razer device connected. See if any HID-compliant mice are visible in device manager")
        }
        println!("\nSupported registry devices:");
        for def in registry.devices() {
            println!("  {:#06x}  {}", def.usb_pid, def.name);
        }
        return;
    }

    println!("{:10}  {:30}  Status", "PID", "Name");
    println!("{:-<60}", "");
    for pid in pids {
        match registry.find_by_pid(pid) {
            Some(definition) => {
                let dev_type = match definition.device_type {
                    razer_hid::DeviceType::Mouse => "mouse",
                    razer_hid::DeviceType::Keyboard => "keyboard",
                };

                let capabilities = get_capabilities(definition);
                println!(
                    "{:<10}  {:<30}  {} [{}]",
                    format!("{pid:#06x}"),
                    definition.name,
                    dev_type,
                    capabilities.join(", "),
                );
            }
            None => println!(
                "{:<10}  {:<30}  (unknown — not in registry)",
                format!("{pid:#06x}"),
                "?"
            ),
        }
    }
}

fn get_capabilities(def: &DeviceDef) -> Vec<&str> {
    let mut caps = Vec::new();
    if def.capabilities.lighting { caps.push("lighting"); }
    if def.capabilities.dpi { caps.push("dpi"); }
    if def.capabilities.dpi_stages { caps.push("dpi-stages"); }
    if def.capabilities.polling_rate { caps.push("polling"); }
    if def.capabilities.battery { caps.push("battery"); }
    if def.capabilities.onboard { caps.push("onboard"); }
    caps
}

pub fn cmd_info(device: &Device, def: &DeviceDef) -> Result<(), String> {
    println!("Device: {}", def.name);
    println!("  PID:            {:#06x}", def.usb_pid);
    println!("  Type:           {:?}", def.device_type);
    println!("  Transaction ID: {:#04x}", def.transaction_id);
    println!("  Wait:           {} us", def.wait_us);
    println!(
        "  DPI range:      {}-{}",
        def.dpi_min.map(|v| v.to_string()).unwrap_or("?".into()),
        def.dpi_max.map(|v| v.to_string()).unwrap_or("?".into()),
    );
    println!(
        "  Capabilities:   lighting={}, dpi={}, dpi_stages={}, polling={}, battery={}",
        def.capabilities.lighting,
        def.capabilities.dpi,
        def.capabilities.dpi_stages,
        def.capabilities.polling_rate,
        def.capabilities.battery
    );
    println!(
        "  LED regions:    {}",
        if def.led_regions.is_empty() {
            "(none)".to_string()
        } else {
            def.led_regions
                .iter()
                .map(|r| format!("{} ({:#04x})", r.name, r.id))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );

    match device.get_serial() {
        Ok(s) => println!("  Serial:         {s}"),
        Err(e) => println!("  Serial:         (read failed: {e})"),
    }
    match device.get_firmware_version() {
        Ok((major, minor)) => println!("  Firmware:       v{major}.{minor}"),
        Err(e) => println!("  Firmware:       (read failed: {e})"),
    }
    Ok(())
}

pub fn cmd_dpi(device: &Device, def: &DeviceDef, x: u16, y: u16) -> Result<(), String> {
    if !def.capabilities.dpi {
        return Err(format!("{} does not support DPI", def.name));
    }
    device.set_dpi(VARSTORE, x, y).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn cmd_get_dpi(device: &Device, definition: &DeviceDef) -> Result<(u16, u16), String> {
    if !definition.capabilities.dpi {
        return Err(format!("{} does not support DPI", definition.name));
    }
    device.get_dpi(VARSTORE).map_err(|e| e.to_string())
}

pub fn cmd_get_dpi_stages(device: &Device, def: &DeviceDef) -> Result<(u8, Vec<DpiStage>), String> {
    if !def.capabilities.dpi_stages {
        return Err(dpi_stages_unsupported(def));
    }
    device.get_dpi_stages(VARSTORE).map_err(|e| e.to_string())
}

pub fn cmd_dpi_stages(device: &Device, def: &DeviceDef, active: u8, values: &[u16]) -> Result<(), String> {
    if !def.capabilities.dpi_stages {
        return Err(dpi_stages_unsupported(def));
    }
    if values.len() < 2 || values.len() > 5 {
        return Err("DPI stages: provide 2-5 values".to_string());
    }
    let stages: Vec<DpiStage> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| DpiStage { index: i as u8, dpi_x: v, dpi_y: v })
        .collect();
    println!("{:?}", stages);
    device.set_dpi_stages(VARSTORE, active, &stages).map_err(|e| e.to_string())?;
    println!("{}: set {} DPI stage(s), active stage {active}", def.name, stages.len());
    for (i, s) in stages.iter().enumerate() {
        let marker = if i as u8 == active { " <== active" } else { "" };
        println!("  stage {}: {}x{}{}", s.index, s.dpi_x, s.dpi_y, marker);
    }
    Ok(())
}

fn dpi_stages_unsupported(def: &DeviceDef) -> String {
    format!(
        "{} does not support DPI stages.\n\
        This mouse's firmware has no DPI-stage table and only \
        supports direct X/Y DPI (use the `dpi` command instead). \n\
        The 'sensitivity stages' feature in Razer Synapse on this device is emulated by the app rewriting the direct \
        DPI value, so it only works while Synapse is running.",
        def.name
    )
}

pub fn cmd_color(device: &Device, def: &DeviceDef, rgb: Rgb, led: u8) -> Result<(), String> {
    if !def.capabilities.lighting {
        return Err(format!("{} does not support lighting", def.name));
    }
    device.set_static_color(NOSTORE, led, rgb).map_err(|e| e.to_string())
}

pub fn set_brightness(device: &Device, led: u8, brightness: u8) -> Result<(), String> {
    device.set_brightness(NOSTORE, led, brightness).map_err(|e| e.to_string())
}

const WAVE_EFFECT_DIRECTION: u8 = 0x01;

/// Send a lighting effect to the device. Uses NOSTORE (volatile) storage but VARSTORE is supported.
pub fn set_effect(device: &Device, led: u8, effect: Effect, color: Rgb, speed: u8) -> Result<(), String> {
    match effect {
        Effect::None => device.set_effect_none(NOSTORE, led),
        Effect::Static => device.set_static_color(NOSTORE, led, color),
        Effect::Breathing => device.set_effect_breathing_single(NOSTORE, led, color),
        Effect::Spectrum => device.set_effect_spectrum(NOSTORE, led),
        Effect::Wave => device.set_effect_wave(NOSTORE, led, WAVE_EFFECT_DIRECTION),
        Effect::Reactive => device.set_effect_reactive(NOSTORE, led, speed, color),
        Effect::Starlight | Effect::Custom => todo!(),
    }.map_err(|e| e.to_string())
}

pub fn cmd_effect(
    device: &Device,
    def: &DeviceDef,
    led: u8,
    effect: Effect,
    rgb: Rgb,
) -> Result<(), String> {
    if !def.capabilities.lighting {
        return Err(format!("{} does not support lighting", def.name));
    }
    set_effect(&device, led, effect,rgb, DEFAULT_SPEED)?;
    println!("{}: set effect {:?} on LED {led:#04x}", def.name, effect);
    Ok(())
}

pub fn cmd_effect_all(
    device: &Device,
    def: &DeviceDef,
    effect: Effect,
    rgb: Rgb,
) -> Result<(), String> {
    if !def.capabilities.lighting {
        return Err(format!("{} does not support lighting", def.name));
    }
    for region in &def.led_regions {
        let led = region.id;
        set_effect(&device, led, effect,rgb, DEFAULT_SPEED)?;
        println!("{}: set effect {:?} on LED {led:#04x}", def.name, effect);
    }
    Ok(())
}

pub fn cmd_brightness(device: &Device, definition: &DeviceDef, value: u8, led: u8) -> Result<(), String> {
    if !definition.capabilities.lighting {
        return Err(format!("{} does not support lighting", definition.name));
    }
    device.set_brightness(NOSTORE, led, value).map_err(|e| e.to_string())
}

pub fn cmd_get_brightness(device: &Device, def: &DeviceDef, led: u8) -> Result<u8, String> {
    if !def.capabilities.lighting {
        return Err(format!("{} does not support lighting", def.name));
    }
    device.get_brightness(NOSTORE, led).map_err(|e| e.to_string())
}

pub fn cmd_polling(device: &Device, def: &DeviceDef, hz: u16) -> Result<(), String> {
    if !def.capabilities.polling_rate {
        return Err(format!("{} does not support polling rate", def.name));
    }
    device.set_polling_rate(hz).map_err(|e| e.to_string())
}

pub fn cmd_get_polling(device: &Device, def: &DeviceDef) -> Result<u16, String> {
    if !def.capabilities.polling_rate {
        return Err(format!("{} does not support polling rate", def.name));
    }
    match device.get_polling_rate().map_err(|e| e.to_string())? {
        Some(hz) => Ok(hz),
        None => Err(format!("{}: polling rate unknown (unrecognized wire code)", def.name)),
    }
}

pub struct Battery {
    pub level: u8,
    pub charging: bool,
}
pub fn cmd_battery(device: &Device, def: &DeviceDef) -> Result<Battery, String> {
    if !def.capabilities.battery {
        return Err(format!("{} does not support battery (wired device)", def.name));
    }
    let level = device.get_battery_level().map_err(|e| e.to_string())?;
    let charging = device.get_charging_status().map_err(|e| e.to_string())?;
    Ok(Battery { level, charging })
}

// =========================================================================
// Profile commands
// =========================================================================

const DEFAULT_COLOR: Rgb = [0, 255, 0];
const DEFAULT_SPEED: u8 = 2;

pub fn cmd_profile_save(_api: &HidApi, _registry: &Registry, args: &[String]) -> Result<(), String> {
    let Some(name) = args.first() else {
        return Err("usage: profile save <name> [--dpi x y] [--polling hz] [--led <id>] [--effect <e>] [--rgb r g b] [--brightness n] ".into());
    };

    let mut settings = ProfileSettings::default();

    let mut led: Option<u8> = None;
    let mut global_zone = ZoneSettings {
        led_id: 0,
        effect: Effect::Static,
        color: DEFAULT_COLOR,
        speed: DEFAULT_SPEED,
        brightness: 128
    };

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dpi" => {
                if i + 2 >= args.len() {
                    return Err("--dpi requires <x> <y>".into());
                }
                let x = args[i + 1].parse::<u16>().map_err(|e| e.to_string())?;
                let y = args[i + 2].parse::<u16>().map_err(|e| e.to_string())?;
                settings.dpi = Some(DpiSettings { x, y });
                i += 3;
            }
            "--effect" => {
                if i + 1 >= args.len() {
                    return Err("--effect requires <static|breathing|spectrum|wave|reactive|none>".into());
                }
                let effect = Effect::parse(&args[i + 1])?;
                let zone = get_zone_or(&mut settings.lighting_zones, led, &mut global_zone);
                zone.effect = effect;

                i += 2;
            }
            "--rgb" => {
                if i + 3 >= args.len() {
                    return Err("--rgb requires <r> <g> <b>".into());
                }
                let r = args[i + 1].parse::<u8>().map_err(|e| e.to_string())?;
                let g = args[i + 2].parse::<u8>().map_err(|e| e.to_string())?;
                let b = args[i + 3].parse::<u8>().map_err(|e| e.to_string())?;
                let zone = get_zone_or(&mut settings.lighting_zones, led, &mut global_zone);
                zone.color = [r, g, b];
                i += 4;
            }
            "--brightness" => {
                if i + 1 >= args.len() {
                    return Err("--brightness requires <0-255>".into());
                }
                let brightness = args[i + 1].parse::<u8>().map_err(|e| e.to_string())?;
                let zone = get_zone_or(&mut settings.lighting_zones, led, &mut global_zone);
                zone.brightness = brightness;
                i += 2;
            }
            "--speed" => {
                if i + 1 >= args.len() {
                    return Err("--speed requires <1-4>".into());
                }
                let speed = args[i + 1].parse::<u8>().map_err(|e| e.to_string())?;
                let zone = get_zone_or(&mut settings.lighting_zones, led, &mut global_zone);
                zone.speed = speed;
                i += 2;
            }
            "--polling" => {
                if i + 1 >= args.len() {
                    return Err("--polling requires <hz>".into());
                }
                let hz = args[i + 1].parse::<u16>().map_err(|e| e.to_string())?;
                settings.polling_hz = Some(hz);
                i += 2;
            }
            "--led" => {
                if i + 1 >= args.len() {
                    return Err("--led requires <id>".into());
                }
                let parsed_led = parse_hex_to_u8(&args[i + 1])?;
                // This check also prevents duplicating zones
                if settings.lighting_zones.iter().find(|z| z.led_id == parsed_led).is_none() {
                    let zone = ZoneSettings {
                        led_id: parsed_led,
                        effect: Effect::Static,
                        color: DEFAULT_COLOR,
                        speed: DEFAULT_SPEED,
                        brightness: 128
                    };
                    settings.lighting_zones.push(zone)
                }
                led = Some(parsed_led);
                i += 2;
            }
            other => return Err(format!("unknown flag {other:?}")),
        }
    }

    if led.is_none() {
        settings.global_zone = Some(global_zone);
    }
    let profile_name = validate_profile_name(name)?;
    let profile = Profile { name: profile_name, settings };
    save_profile(&profile)?;
    println!("Saved profile {:?}", profile.name);
    Ok(())
}

fn get_zone_or<'a>(
    zones: &'a mut Vec<ZoneSettings>,
    led: Option<u8>,
    global_zone: &'a mut ZoneSettings,
) -> &'a mut ZoneSettings {
    match led {
        Some(led_id) => zones
            .iter_mut()
            .find(|z| z.led_id == led_id)
            .expect("lighting zone should exist for this LED"),
        None => global_zone,
    }
}

pub fn cmd_profile_apply(device: &Device, definition: &DeviceDef, name: &str) -> Result<(), String> {
    let profile = load_profile(name)?;
    let settings = &profile.settings;
    let pid = definition.usb_pid;
    match apply_settings(device, definition, settings) {
        Ok(()) => println!("Applied {:?} to {} ({pid:#06x})", profile.name, definition.name),
        Err(e) => eprintln!("Failed to apply to {pid:#06x}: {e}"),
    }
    Ok(())
}

pub fn cmd_profile_list() {
    let names = list_profiles();
    let dir = profiles_dir();
    if names.is_empty() {
        println!("No saved profiles (stored in {})", dir.display());
        return;
    }
    println!("Profiles ({}):", dir.display());
    for name in names {
        println!("  {name}");
    }
}

pub fn cmd_profile_show(name: &str) -> Result<(), String> {
    let profile = load_profile(name)?;
    let json = serde_json::to_string_pretty(&profile)
        .map_err(|e| e.to_string())?;
    println!("{json}");
    Ok(())
}

pub fn cmd_profile_delete(name: &str) -> Result<(), String> {
    delete_profile(name)?;
    println!("Deleted profile {name:?}");
    Ok(())
}

pub fn apply_profile(device: &Device, def: &DeviceDef, name: &str) -> Result<Profile, String> {
    let profile = load_profile(name)?;
    apply_settings(device, def, &profile.settings)?;
    Ok(profile)
}

// =========================================================================
// Profile store
// =========================================================================

const PROFILES_PATH_ENV_VAR: &str = "RAZER_CLI_PROFILES_DIR";
const CONFIG_FOLDER: &str = ".razer-win-cli";

fn profiles_dir() -> PathBuf {
    if let Some(dir) = env::var_os(PROFILES_PATH_ENV_VAR) {
        return PathBuf::from(dir);
    }
    if let Some(home) = get_home_directory() {
        return PathBuf::from(home).join(CONFIG_FOLDER).join("profiles");
    }
    return PathBuf::from("profiles")
}

#[cfg(windows)]
fn get_home_directory() -> Option<OsString> {
    env::var_os("USERPROFILE")
}

#[cfg(not(windows))]
fn get_home_directory() -> Option<OsString> {
    env::var_os("HOME")
}

// =========================================================================
// Rebind config store
// =========================================================================

const REBINDS_PATH_ENV_VAR: &str = "RAZER_CLI_REBINDS_PATH";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RebindConfig {
    #[serde(default)]
    pub bindings: Vec<RebindEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebindEntry {
    pub from: String,
    pub to: String,
}

fn config_dir() -> PathBuf {
    if let Some(home) = get_home_directory() {
        PathBuf::from(home).join(CONFIG_FOLDER)
    } else {
        PathBuf::from(CONFIG_FOLDER)
    }
}

fn rebinds_path() -> PathBuf {
    if let Some(path) = env::var_os(REBINDS_PATH_ENV_VAR) {
        return PathBuf::from(path);
    }
    config_dir().join("rebinds.json")
}

pub fn load_rebinds() -> Result<RebindConfig, String> {
    let path = rebinds_path();
    let src = match read_to_string(&path) {
        Ok(src) => src,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RebindConfig::default())
        }
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    serde_json::from_str(&src).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn save_rebinds(config: &RebindConfig) -> Result<(), String> {
    let path = rebinds_path();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let json = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    write(&path, json).map_err(|e| format!("write {}: {e}", path.display()))
}

fn profile_path(name: &str) -> Result<PathBuf, String> {
    let safe_name = validate_profile_name(name)?;
    let json_name = format!("{safe_name}.json");
    Ok(profiles_dir().join(json_name))
}

pub fn save_profile(profile: &Profile) -> Result<(), String> {
    create_dir_all(profiles_dir())
        .map_err(|e| e.to_string())?;

    let path = profile_path(&profile.name)?;
    let json = serde_json::to_string_pretty(profile)
        .map_err(|e| e.to_string())?;
    write(&path, json)
        .map_err(|e| format!("write {}: {e}", path.display()))
}

pub fn load_profile(name: &str) -> Result<Profile, String> {
    let path = profile_path(name)?;

    let src = read_to_string(&path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_str(&src)
        .map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn list_profiles() -> Vec<String> {
    let dir = profiles_dir();
    let Ok(entries) = read_dir(&dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension() else {
            continue
        };
        if ext != "json" {
            continue
        }
        // Convert to valid UTF-8, can fail if a filename has invalid encoding
        let Some(stem_os) = path.file_stem() else {
            continue
        };
        if let Some(stem) = stem_os.to_str() {
            names.push(stem.to_string())
        };
    }
    names.sort();
    names
}

pub fn delete_profile(name: &str) -> Result<(), String> {
    let path = profile_path(name)?;
    match remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn validate_profile_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("profile name must be 1-64 chars".to_string());
    }
    let ok = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_');
    if ok {
        Ok(trimmed.to_string())
    } else {
        Err("profile name contains invalid characters (allowed: alphanumeric characters, space, -, _)".to_string())
    }
}

/// Extract `--pid <value>` (or `-p <value>`) from the argument list.
/// Returns (resolved PID, remaining args with --pid removed).
/// If --pid is absent, auto-detects the connected device.
pub fn resolve_pid(
    api: &HidApi,
    registry: &Registry,
    args: &[String],
) -> Result<(u16, Vec<String>), String> {
    let mut pid: Option<u16> = None;
    let mut remaining: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if (args[i] == "--pid" || args[i] == "-p") && i + 1 < args.len() {
            pid = Some(parse_hex_to_u16(&args[i + 1])?);
            i += 2;
        } else {
            remaining.push(args[i].clone());
            i += 1;
        }
    }
    let pid = match pid {
        Some(p) => p,
        None => auto_detect_pid(api, registry)?,
    };
    Ok((pid, remaining))
}

/// Open a device by PID, then put it in driver mode so it accepts config commands.
/// Best-effort on the mode switch — some devices don't need it.
pub fn open_device<'a>(api: &HidApi, registry: &'a Registry, pid: u16) -> Result<(Device, &'a DeviceDef), String> {
    let Some(definition) = registry.find_by_pid(pid) else {
        return Err(format!("PID {pid:#06x} is not in the device registry"));
    };

    let device = match Device::open(api, pid, definition.transaction_id, definition.wait_us) {
        Ok(d) => d,
        Err(e) => return Err(match e {
            TransportError::DeviceNotFound { .. } | TransportError::NoInterface { .. } => {
                format!("{} not found. Is it plugged in?", definition.name)
            }
            other => other.to_string(),
        })
    };

    // Optionally put the device in driver mode (OpenRazer does this on daemon startup).
    // Without it some devices may intermittently reject commands with 0x05.
    let _ = device.set_device_mode(mode::DRIVER);

    Ok((device, definition))
}

/// Apply profile settings bundle to an open device.
fn apply_settings(device: &Device, def: &DeviceDef, settings: &ProfileSettings) -> Result<(), String> {
    if def.capabilities.lighting {
        if let Some(zone) = settings.global_zone {
            cmd_effect_all(device, def, zone.effect, zone.color)?
        } else if !settings.lighting_zones.is_empty() {
            for zone in &settings.lighting_zones {
                set_effect(device, zone.led_id, zone.effect, zone.color, zone.speed)?;
                set_brightness(device, zone.led_id, zone.brightness)?;
            }
        }
    }
    if def.capabilities.dpi {
        if let Some(d) = settings.dpi {
            device.set_dpi(VARSTORE, d.x, d.y)
                .map_err(|e| format!("set dpi: {e}"))?;
        }
    }
    if def.capabilities.polling_rate {
        if let Some(hz) = settings.polling_hz {
            device.set_polling_rate(hz).map_err(|e| format!("set polling rate: {e}"))?;
        }
    }
    Ok(())
}