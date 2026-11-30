//! adb-qr: empareja un dispositivo Android por depuración inalámbrica
//! mostrando un código QR en la terminal (igual que Android Studio).
//!
//! Flujo:
//! 1. Genera nombre de servicio + contraseña y los muestra como QR
//!    (`WIFI:T:ADB;S:<nombre>;P:<contraseña>;;`).
//! 2. El teléfono escanea el QR y anuncia `_adb-tls-pairing._tcp` por mDNS.
//! 3. Lo detectamos con `adb mdns services` y ejecutamos `adb pair`.
//! 4. Esperamos el servicio `_adb-tls-connect._tcp` de esa IP; si adb no se conecta
//!    solo por mDNS, hacemos `adb connect` (evita entradas duplicadas).

use std::fs::File;
use std::io::{Read, Write};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant};

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;

const CHARSET: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
const PAIRING: &str = "_adb-tls-pairing._tcp";
const CONNECT: &str = "_adb-tls-connect._tcp";

struct Options {
    timeout: Duration,
    light_terminal: bool,
}

struct Service {
    name: String,
    kind: String,
    addr: String,
}

impl Service {
    fn ip(&self) -> &str {
        self.addr.rsplit_once(':').map_or(&self.addr, |(ip, _)| ip)
    }
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };
    match run(&opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("\n✗ {e}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args() -> Result<Options, String> {
    let mut opts = Options { timeout: Duration::from_secs(120), light_terminal: false };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-t" | "--timeout" => {
                let secs = args
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .ok_or("--timeout requiere un número de segundos")?;
                opts.timeout = Duration::from_secs(secs);
            }
            "-l" | "--light" => opts.light_terminal = true,
            "-h" | "--help" => {
                println!(
                    "adb-qr — empareja Android por Wi-Fi escaneando un QR en la terminal\n\n\
                     Uso: adb-qr [opciones]\n\n\
                     Opciones:\n  \
                     -t, --timeout <seg>  Tiempo máximo de espera del escaneo (por defecto 120)\n  \
                     -l, --light          Usar colores para terminal de fondo claro\n  \
                     -h, --help           Mostrar esta ayuda\n\n\
                     En el teléfono: Opciones de desarrollador → Depuración inalámbrica →\n\
                     Vincular dispositivo con código QR."
                );
                std::process::exit(0);
            }
            other => return Err(format!("Opción desconocida: {other} (usa --help)")),
        }
    }
    Ok(opts)
}

fn run(opts: &Options) -> Result<(), String> {
    adb(&["start-server"])?;

    let name = format!("adb-qr-{}", random_string(8));
    let password = random_string(12);
    let payload = format!("WIFI:T:ADB;S:{name};P:{password};;");

    print_qr(&payload, opts.light_terminal)?;
    println!("Escanea con: Depuración inalámbrica → Vincular dispositivo con código QR");
    println!("(PC y teléfono deben estar en la misma red Wi-Fi)\n");

    // 1. Esperar a que el teléfono anuncie el servicio de emparejamiento.
    let pairing = wait_for("Esperando escaneo", opts.timeout, || {
        mdns_services().into_iter().find(|s| s.kind.starts_with(PAIRING) && s.name == name)
    })
    .ok_or("Tiempo agotado: no se detectó el teléfono. ¿Misma red? ¿mDNS bloqueado por el firewall?")?;

    println!("✓ Teléfono detectado en {}", pairing.addr);

    // 2. Emparejar.
    let out = adb(&["pair", &pairing.addr, &password])?;
    if !out.contains("Successfully paired") {
        return Err(format!("Falló el emparejamiento:\n{}", out.trim()));
    }
    println!("✓ Emparejado");

    // 3. Conectar al servicio de conexión de la misma IP.
    let ip = pairing.ip().to_string();
    let connect = wait_for("Buscando servicio de conexión", Duration::from_secs(30), || {
        mdns_services().into_iter().find(|s| s.kind.starts_with(CONNECT) && s.ip() == ip)
    })
    .ok_or("Emparejado, pero no apareció el servicio de conexión. Prueba `adb connect IP:PUERTO` con el puerto que muestra el teléfono.")?;

    // El servidor de adb suele conectarse solo por mDNS a los dispositivos ya
    // emparejados (serial `<nombre>._adb-tls-connect._tcp`). Si además hiciéramos
    // `adb connect IP:PUERTO` el dispositivo aparecería duplicado, así que primero
    // esperamos esa conexión automática y solo conectamos a mano si no llega.
    let auto = wait_for("Esperando conexión automática", Duration::from_secs(8), || {
        connected_serials().into_iter().find(|s| s.starts_with(&connect.name) || *s == connect.addr)
    });
    let serial = match auto {
        Some(serial) => serial,
        None => {
            let out = adb(&["connect", &connect.addr])?;
            if !out.contains("connected to") {
                return Err(format!("Falló la conexión:\n{}", out.trim()));
            }
            connect.addr.clone()
        }
    };
    println!("✓ Conectado a {serial}\n");

    print!("{}", adb(&["devices", "-l"])?);
    println!("Listo: dispositivo conectado por ADB inalámbrico.");
    Ok(())
}

fn print_qr(payload: &str, light_terminal: bool) -> Result<(), String> {
    let code = QrCode::new(payload.as_bytes()).map_err(|e| format!("No se pudo generar el QR: {e}"))?;
    let mut renderer = code.render::<Dense1x2>();
    renderer.quiet_zone(true);
    // En terminales oscuras el "espacio" es negro, así que invertimos para que
    // el QR se vea oscuro sobre claro, como lo esperan los lectores.
    if !light_terminal {
        renderer.dark_color(Dense1x2::Light).light_color(Dense1x2::Dark);
    }
    println!("\n{}\n", renderer.build());
    Ok(())
}

/// Repite `check` cada segundo hasta obtener un valor o agotar `timeout`.
fn wait_for<T>(label: &str, timeout: Duration, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let mut i = 0;
    while start.elapsed() < timeout {
        if let Some(v) = check() {
            print!("\r\x1b[2K");
            let _ = std::io::stdout().flush();
            return Some(v);
        }
        let left = timeout.saturating_sub(start.elapsed()).as_secs();
        print!("\r{} {label}… ({left}s)", spinner[i % spinner.len()]);
        let _ = std::io::stdout().flush();
        i += 1;
        thread::sleep(Duration::from_millis(500));
    }
    print!("\r\x1b[2K");
    None
}

/// Parsea la salida de `adb mdns services`:
/// `nombre<TAB>_adb-tls-pairing._tcp<TAB>192.168.1.5:41234`
fn mdns_services() -> Vec<Service> {
    let Ok(out) = adb(&["mdns", "services"]) else { return Vec::new() };
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (name, kind, addr) = (parts.next()?, parts.next()?, parts.next()?);
            kind.starts_with("_adb").then(|| Service {
                name: name.to_string(),
                kind: kind.to_string(),
                addr: addr.to_string(),
            })
        })
        .collect()
}

/// Seriales en estado `device` según `adb devices`.
fn connected_serials() -> Vec<String> {
    let Ok(out) = adb(&["devices"]) else { return Vec::new() };
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let (serial, state) = line.split_once('\t')?;
            (state.trim() == "device").then(|| serial.to_string())
        })
        .collect()
}

fn adb(args: &[&str]) -> Result<String, String> {
    let out = Command::new("adb")
        .args(args)
        .output()
        .map_err(|e| format!("No se pudo ejecutar adb ({e}). ¿Está en el PATH?"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(text)
}

fn random_string(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("no se pudo leer /dev/urandom");
    // 32 caracteres → 256 % 32 == 0, sin sesgo.
    bytes.iter().map(|b| CHARSET[*b as usize % CHARSET.len()] as char).collect()
}
