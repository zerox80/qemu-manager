# vmctl: QEMU/KVM-VMs von der Kommandozeile steuern

Zwei Skripte, die zusammen eine VM in einem Ordner ergeben:

- **`vmctl`** · Kommandozeilen-Werkzeug (Python 3, ohne Zusatzpakete) zum Starten,
  Herunterfahren, Snapshotten und zur Bedienung der VM (PowerShell per SSH, Screenshot,
  Tastatur, Monitor).
- **`start.sh`** · startet die VM unter QEMU/KVM (UEFI ohne Secure Boot, NVMe, e1000e,
  Hyper-V-Enlightenments für Windows). Legt bei der ersten Ausführung `disk.qcow2` und
  `OVMF_VARS.fd` an.

Die Oberfläche (`qemu-manager`) erkennt einen solchen Ordner automatisch und nutzt `vmctl`,
wo es gibt (Start/Stopp, Snapshots, SSH). Ohne `vmctl` greift sie auf `start.sh` und
Monitor-Befehle zurück.

## Einrichtung

1. Ordner anlegen, z. B. `~/VMs/meine-vm/`, `vmctl` und `start.sh` hineinkopieren
   und beide ausführbar machen (`chmod +x vmctl start.sh`).
2. `vmctl.conf` anlegen (Vorlage: `vmctl.conf.example`, Schlüssel siehe unten) und an die VM anpassen.
3. SSH-Schlüssel bereitstellen: `ssh/id_ed25519` (privater Schlüssel) im Ordner. Der
   zugehörige öffentliche Schlüssel muss in der VM bei einem Benutzer mit
   Administrationsrechte hinterlegt sein (unter Windows OpenSSH-Server z. B. in
   `C:\ProgramData\ssh\administrators_authorized_keys`).
4. Start: `./vmctl start` (oder direkt `./start.sh`; für die Erstinstallation
   `ISO=/Pfad/zum.iso ./vmctl start install`).

## vmctl.conf

Eine Zeile pro Wert, `#` leitet Kommentare ein. Umgebungsvariablen überschreiben die Datei.

```ini
# NAME=meine-vm          QEMU-Prozessname (-name …,process=…); Standard: Ordnername
# SSH_PORT=2222          Port auf 127.0.0.1, der in der VM auf Port 22 zeigt
# SSH_USER=admin         Benutzer in der VM (mit Administrationsrechten)
# DISK=disk.qcow2        Platte, relativ zum Ordner oder absolut
# VARS=OVMF_VARS.fd      UEFI-Variablen (Snapshots sichern sie mit)
```

`SSH_PORT` muss dem `hostfwd` in `start.sh` entsprechen. `vmctl start` gibt `NAME` und
`SSH_PORT` als `VM_NAME`/`SSH_PORT` an `start.sh` weiter, damit beide Skripte denselben
Wert nutzen. `RDP_PORT` gebraucht nur `start.sh` und lässt sich als Umgebungsvariable
setzen (`RDP_PORT=33891 ./start.sh`).

## Befehle

```bash
./vmctl start [install]        # VM starten (Hintergrund, mit QEMU-Fenster)
./vmctl stop                   # sauber herunterfahren (per SSH, sonst ACPI), warten bis aus
./vmctl kill                   # hart ausschalten (nur im Notfall)
./vmctl status                 # läuft QEMU? SSH erreichbar?
./vmctl ps '<PowerShell>'      # PowerShell in der VM ausführen, alles auf stdout
./vmctl ps - < skript.ps1      # mehrzeilige Skripte über stdin
./vmctl ps-file SKRIPT.ps1     # lokale .ps1-Datei in der VM ausführen
./vmctl ssh [args]             # interaktive SSH-Sitzung bzw. beliebige ssh-Argumente
./vmctl copy-to LOKAL REMOTE   # Datei/Ordner in die VM kopieren (scp)
./vmctl copy-from REMOTE LOKAL # Datei/Ordner aus der VM holen (scp)
./vmctl screenshot [DATEI]     # Bildschirm als PNG (Standard screenshot.png)
./vmctl key COMBO...           # Tasten, z. B. ctrl-alt-delete, meta_l-r, ret
./vmctl type 'TEXT'            # Text tippen (deutsches Tastaturlayout in der VM)
./vmctl monitor 'info status'  # roher HMP-Befehl
./vmctl update status|start    # Windows Update (s.u.)
./vmctl snapshot list|create NAME|restore NAME|delete NAME
                               # Snapshots von Platte + UEFI-Variablen, nur bei aus
```

Ausgabe von `ps`: Warnungen beginnen mit `WARNUNG:`, Fehler mit `FEHLER:`; bei Fehlern ist
der Exit-Code 1. Windows PowerShell 5.1 kennt kein `&&`/`||` und keinen ternären Operator.
Für Remote-Pfade in `copy-to`/`copy-from` Schrägstriche verwenden (`C:/Users/…`).

## Windows Update (`vmctl update`)

`update` setzt in der VM eine geplante Aufgabe `Windows-Update-Setup` (läuft als SYSTEM,
weil die Windows-Update-API aus SSH-Sitzungen nicht installiert) und ein Verzeichnis
`C:\Setup` mit `wu.log` voraus. `update status` meldet auch dann zuverlässig, wenn die
Aufgabe fehlt ("Update-Aufgabe: nicht vorhanden"). Wer das nicht braucht, kann den Befehl
im Skript entfernen oder ignorieren.

## Was gebraucht wird

- `qemu-system-x86_64` und `qemu-img` (aus dem QEMU-Paket der Distribution)
- `ssh`/`scp` (OpenSSH-Client)
- UEFI-Firmware (OVMF) von der Distribution; `start.sh` durchsucht die üblichen Pfade
  (`/usr/share/OVMF`, `/usr/share/edk2/ovmf`, …) oder nimmt `OVMF_CODE=`/`OVMF_VARS=`
- Für RDP aus dem Host: `xfreerdp` (optional)

## Hinweise

- `stop`, `kill` und `snapshot restore`/`delete` wirken direkt auf die VM; `restore` und
  `delete` verwerfen den Stand der VM.
- Kennwörter gehören nicht in das Skript oder die `vmctl.conf`; sie stehen im eigenen
  Ordner (z. B. `CREDENTIALS.txt`) und werden von hier nicht angefasst.
- Der HMP-Monitor nimmt nur einen Client gleichzeitig an; die Oberfläche und `vmctl`
  belegen ihn jeweils nur kurz.
