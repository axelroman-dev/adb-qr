# adb-qr

Empareja y conecta un dispositivo Android por **depuración inalámbrica** escaneando un código QR directamente en la terminal, igual que lo hace Android Studio.

## Requisitos

- `adb` (platform-tools) en el `PATH`
- Android 11 o superior
- PC y teléfono en la misma red Wi-Fi (con mDNS permitido, UDP 5353)

## Instalación

```sh
cargo install --git https://github.com/axelroman-dev/adb-qr
```

## Uso

```sh
adb-qr              # muestra el QR y espera hasta 120 s
adb-qr -t 60        # cambia el tiempo de espera
adb-qr --light      # colores para terminal de fondo claro
```

En el teléfono: **Opciones de desarrollador → Depuración inalámbrica → Vincular dispositivo con código QR**.

## Cómo funciona

1. Genera un nombre de servicio y una contraseña aleatorios y los muestra como QR (`WIFI:T:ADB;S:<nombre>;P:<contraseña>;;`).
2. Al escanearlo, el teléfono anuncia `_adb-tls-pairing._tcp` por mDNS; se detecta con `adb mdns services`.
3. Ejecuta `adb pair` con la contraseña.
4. Busca el servicio `_adb-tls-connect._tcp` de la misma IP y ejecuta `adb connect`.
