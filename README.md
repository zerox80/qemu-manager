# QEMU-Manager

Desktop-Oberfläche im Stil des VirtualBox-Managers für **alle QEMU-VMs auf dem Rechner**:
Liste mit Status, Detailansicht, Live-Vorschau laufender VMs, Snapshots, Start/Stopp und
RDP/SSH per Klick. Rust + egui/eframe, deutsche Oberfläche, ruhiges dunkles Design nach
GNOME-Vorbild (neutrale Grautöne, ein gedämpftes Blau, Farbe sonst nur als Statuspunkt).

![Liste mit Details](docs/liste.png)

![Übersicht mit Live-Vorschau](docs/uebersicht.png)

## Installation

Fertige Pakete für x86_64 liegen unter [Releases](https://github.com/zerox80/qemu-manager/releases). Jedes Release wird vorher
automatisch auf Debian 12, Ubuntu 24.04, Fedora und openSUSE Tumbleweed installiert und aufgerufen.

### Debian / Ubuntu

```bash
wget https://github.com/zerox80/qemu-manager/releases/download/v0.1.0/qemu-manager_0.1.0-1_amd64.deb
```

```bash
sudo apt install ./qemu-manager_0.1.0-1_amd64.deb
```

### Fedora

```bash
sudo dnf install https://github.com/zerox80/qemu-manager/releases/download/v0.1.0/qemu-manager-0.1.0-1.x86_64.rpm
```

### openSUSE

```bash
sudo zypper install --allow-unsigned-rpm https://github.com/zerox80/qemu-manager/releases/download/v0.1.0/qemu-manager-0.1.0-1.x86_64.rpm
```

### Gentoo

Dieses Repository ist zugleich ein Gentoo-Overlay (`app-emulation/qemu-manager`). Einmal einrichten:

```bash
sudo emerge --ask --noreplace app-eselect/eselect-repository dev-vcs/git
```

```bash
sudo eselect repository add qemu-manager git https://github.com/zerox80/qemu-manager.git
```

```bash
sudo emaint sync -r qemu-manager
```

Das Paket ist als `~amd64` markiert. Auf einem stabilen System (`ACCEPT_KEYWORDS="amd64"`) erst freischalten:

```bash
echo 'app-emulation/qemu-manager ~amd64' | sudo tee /etc/portage/package.accept_keywords/qemu-manager
```

Dann installieren:

```bash
sudo emerge --ask app-emulation/qemu-manager
```

Updates kommen mit dem normalen `emaint sync` bzw. `emerge --sync` und `emerge -uDN @world`.
Gebaut wird aus dem Quelltext; dafür braucht es Rust ab 1.95 (`dev-lang/rust` oder `dev-lang/rust-bin`).
Entfernen:

```bash
sudo emerge --ask --depclean app-emulation/qemu-manager
```

```bash
sudo eselect repository remove qemu-manager
```

### Andere Distributionen

`qemu-manager-<version>-x86_64-linux.tar.gz` aus dem Release enthält das Programm, den Desktop-Eintrag und das
Symbol. Das Programm nach `/usr/local/bin` kopieren, `qemu-manager.desktop` nach `~/.local/share/applications`
und `qemu-manager.svg` nach `~/.local/share/icons/hicolor/scalable/apps`.

## Aus dem Quelltext bauen

Braucht Rust ab 1.95.

```bash
cargo build --release
```

```bash
./target/release/qemu-manager
```

Oder direkt installieren (nach `~/.cargo/bin`):

```bash
cargo install --locked --git https://github.com/zerox80/qemu-manager
```

Ohne Oberfläche, nur zum Nachsehen, was gefunden wird:

```bash
qemu-manager --list
```

Weitere Optionen: `--dir PFAD` (zusätzlicher Suchordner nur für diesen Start), `--view liste|uebersicht`,
`--help`. Zum Testen gibt es `--screenshot DATEI.png --delay SEK --quit --select NAME --tab details|snapshots|protokoll
--scroll PIXEL --einstellungen`: Die App speichert damit ein Bild ihres eigenen Fensters (GNOME/Wayland lässt fremde
Screenshot-Werkzeuge nicht zu). In diesem Modus nimmt das Fenster keine Eingaben an und holt sich keinen Fokus,
damit versehentliche Tastendrücke oder Klicks nichts auslösen.

Zur Laufzeit gebraucht: `qemu-img`. Optional: `xfreerdp`/`xfreerdp3` (RDP),
ein Terminal (`kgx`, `ptyxis`, `gnome-terminal`, `konsole`, `alacritty`, `kitty`, `foot`, `wezterm`, `xterm`; einstellbar),
`quickemu` für `*.conf`-VMs, `fc-match` (fontconfig) für die Schriftwahl. Welche Programme gefunden wurden,
steht in den Einstellungen unter „Programme“.

## Was gefunden wird

Alle Quellen werden zusammengeführt, Doppelte entfallen (Zuordnung über Monitor-Socket, PID-Datei,
Plattenpfad, `process=`-Name und Arbeitsordner):

1. **Laufende Prozesse** `qemu-system-*` aus `/proc/*/cmdline`: Name aus `-name X,process=Y`, RAM, vCPUs,
   Platten, Portweiterleitungen (`hostfwd=`), Monitor-Socket, Firmware, CPU-Last und RSS.
2. **VM-Ordner** unter den Suchordnern (Standard `~/VMs`, Tiefe 3) mit `start.sh`, `vmctl`, `disk.qcow2`,
   `OVMF_VARS.fd`, `monitor.sock`, `qemu.pid`, `qemu.log`, `snapshots/`, `AGENTS.md`.
   `start.sh` wird gelesen (nicht ausgeführt), damit Daten auch bei ausgeschalteter VM stimmen.
   Aus `AGENTS.md` kommen Beschreibung und die Eckdaten-Tabelle (Zeilen mit Kennwörtern werden übersprungen).
3. **Lose Plattenabbilder** (`*.qcow2`, `*.img`, `*.raw`, `*.vmdk`, …) in den Suchordnern,
   **quickemu**-`*.conf` und **libvirt**-XML aus `~/.config/libvirt/qemu/` (virsh wird nicht gebraucht).

VirtualBox-VMs (Ordner mit `*.vbox` oder einem `vmctl`, das `VBoxManage` aufruft) werden übersprungen.

Plattengrößen und Snapshots kommen aus `qemu-img info -U` (liest auch bei laufender VM, ohne Sperre).

## vmctl: QEMU/KVM-VMs von der Kommandozeile steuern

Unter [`vmctl/`](vmctl/) liegen zwei Skripte für dieselbe Aufgabe ohne Oberfläche:
`vmctl` steuert eine VM in ihrem eigenen Ordner von der Kommandozeile (Start/Stopp,
Snapshots, PowerShell per SSH, Screenshot, Tastatur, QEMU-Monitor; Python 3 ohne
Zusatzpakete), `start.sh` ist ein Beispiel zum Starten einer Windows-VM unter QEMU/KVM.
Legt man beide Skripte in einen VM-Ordner, erkennt die Oberfläche ihn und nutzt `vmctl`
für Start/Stopp, Snapshots und SSH. Einrichtung, `vmctl.conf` und alle Befehle:
[vmctl/README.md](vmctl/README.md).

## Bedienung

- **Aufbau wie im VirtualBox-Manager:** oben die Werkzeugleiste für die gewählte Maschine, links die Liste
  (Gruppen „Virtuelle Maschinen“ und „Lose Plattenabbilder“, je mit kleinem Vorschaubild und Statuspunkt), rechts die Maschine mit den Reitern **Details**, **Snapshots** und **Protokoll**.
  Oben rechts: Suche, Umschalter **Liste/Übersicht** und das Menü (≡) mit Neu einlesen, Aktionsprotokoll,
  Einstellungen und Beenden. Die **Übersicht** zeigt alle Maschinen als Raster mit Vorschaubildern; ein Doppelklick
  öffnet die Maschine in der Liste.
- **Details:** Allgemein, System (bei laufender VM mit CPU-Verlauf und belegtem RAM), Vorschau, Massenspeicher,
  Netzwerk (Portweiterleitungen mit Verbinden/Terminal/Öffnen/Kopieren), Eckdaten aus `AGENTS.md`, Dateien.
- **Live-Vorschau:** Für laufende VMs holt die App per HMP-Monitor (`screendump … -f png`) ein Bild,
  für die gewählte VM alle 0,7 s, für die übrigen alle 2,5 s (einstellbar). Klick auf das Bild vergrößert es.
  Ist der Bildschirm des Gasts im Energiesparmodus, steht „Bildschirm des Gasts ist aus“ statt eines schwarzen Bilds da.
- **Werkzeugleiste:** Starten, Herunterfahren, Ausschalten, Pause/Fortsetzen, RDP, SSH; unter „⋯“ Strg+Alt+Entf senden,
  Ordner öffnen und große Vorschau. Gibt es im VM-Ordner ein `vmctl`, nutzt die App es
  (`vmctl start|stop|kill`, `vmctl snapshot create|restore|delete NAME`, `vmctl ssh`). Sonst:
  `start.sh` bzw. `quickemu`, Monitor-Befehle (`system_powerdown`, `quit`, `stop`, `cont`, `sendkey`)
  und `qemu-img snapshot` (nur bei ausgeschalteter VM).
- **Snapshots:** Tabelle mit Name, Datum und Inhalt; Snapshot wählen, dann Wiederherstellen oder Löschen.
  Erstellen, Wiederherstellen und Löschen gehen nur bei ausgeschalteter VM.
- Herunterfahren, Ausschalten, Snapshot wiederherstellen und Snapshot löschen fragen immer vorher nach.
- Das Ergebnis jeder Aktion steht kurz in der Statusleiste; alle Ausgaben stehen im **Aktionsprotokoll**
  (unten rechts oder im Menü) und im Reiter Protokoll der jeweiligen Maschine, dort auch `qemu.log` und die Befehlszeile.
- Tasten: `F5` neu einlesen, `Strg+F` suchen, `↑`/`↓` Maschine wechseln, `Esc` schließt die große Vorschau,
  `Strg+Q` beendet.

## Einstellungen

Menü oben rechts (≡) → Einstellungen: Suchordner, Suchtiefe, Vorschau-Takt, Terminal-Befehl, zusätzliche
xfreerdp-Argumente, ob das RDP-Kennwort übergeben wird; außerdem, welche Programme gefunden wurden. Gespeichert in
`~/.config/qemu-manager/config.json` (erst, wenn man in den Einstellungen speichert).

## Sicherheit

- Kennwörter aus `CREDENTIALS.txt` werden nie angezeigt, geloggt oder auf stdout ausgegeben.
  Für RDP gehen sie ausschließlich über stdin an `xfreerdp /args-from:stdin`, nie in der Befehlszeile
  (die wäre in `/proc` für alle lesbar). Die angezeigte QEMU-Befehlszeile maskiert `password=`-Werte.
- Vorschaubilder landen kurz in `$XDG_RUNTIME_DIR/qemu-manager/` (Modus 0700) und werden sofort gelöscht.
- Die App schreibt nichts in die VM-Ordner, außer durch Aktionen, die man selbst auslöst
  (z. B. `qemu.log` beim Start über `start.sh`).
- Der HMP-Monitor nimmt nur einen Client gleichzeitig an. Die Vorschau belegt ihn pro Bild nur kurz
  (typisch 100–300 ms); ein gleichzeitiges `vmctl` wartet so lange. Wer das nicht möchte, stellt den
  Vorschau-Takt in den Einstellungen höher.

## Neue Version veröffentlichen

1. Version in `Cargo.toml` erhöhen, `cargo build` (aktualisiert `Cargo.lock`), committen.
2. Tag setzen und pushen, z. B. `git tag v0.2.0 && git push origin main v0.2.0`.

Der Workflow [Release](.github/workflows/release.yml) baut dann deb, rpm, tar.gz und das Crate-Archiv für Gentoo,
installiert die Pakete zur Probe auf vier Distributionen, legt das GitHub-Release an und trägt anschließend
ebuild und Manifest der neuen Version ins Overlay auf `main` ein (`packaging/gentoo-bump.sh`).
Ändern sich die Lizenzen der Rust-Abhängigkeiten, gehört die `LICENSE`-Zeile im ebuild von Hand nachgezogen.

## Lizenz

MIT, siehe [LICENSE](LICENSE).
