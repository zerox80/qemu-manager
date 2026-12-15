//! Datenmodell: was über eine VM bekannt ist.

use std::path::PathBuf;

/// Woher eine VM stammt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VmKind {
    /// Ordner mit start.sh / vmctl / disk.qcow2 …
    Folder,
    /// quickemu-Konfiguration (*.conf)
    Quickemu,
    /// libvirt-Domain-XML
    Libvirt,
    /// Loses Plattenabbild ohne Startskript
    LooseDisk,
    /// Laufender QEMU-Prozess ohne erkennbaren Ordner
    Process,
}

impl VmKind {
    pub fn label(self) -> &'static str {
        match self {
            VmKind::Folder => "QEMU/KVM",
            VmKind::Quickemu => "quickemu",
            VmKind::Libvirt => "libvirt",
            VmKind::LooseDisk => "Abbild",
            VmKind::Process => "Prozess",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Running,
    Paused,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortFwd {
    pub proto: String,
    pub host_addr: String,
    pub host_port: u16,
    pub guest_port: u16,
}

impl PortFwd {
    pub fn service(&self) -> &'static str {
        match self.guest_port {
            22 => "SSH",
            3389 => "RDP",
            80 | 8080 => "HTTP",
            443 | 8443 => "HTTPS",
            5985 | 5986 => "WinRM",
            5900..=5999 => "VNC",
            _ => "TCP",
        }
    }

    pub fn host(&self) -> String {
        let addr = if self.host_addr.is_empty() || self.host_addr == "0.0.0.0" {
            "127.0.0.1"
        } else {
            self.host_addr.as_str()
        };
        format!("{addr}:{}", self.host_port)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskRef {
    pub path: PathBuf,
    pub format: Option<String>,
    pub interface: Option<String>,
    pub cdrom: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Firmware {
    #[default]
    Unknown,
    Bios,
    Uefi { secure_boot: bool },
}

impl Firmware {
    pub fn label(&self) -> String {
        match self {
            Firmware::Unknown => "–".into(),
            Firmware::Bios => "BIOS (SeaBIOS)".into(),
            Firmware::Uefi { secure_boot: true } => "UEFI (OVMF, Secure Boot)".into(),
            Firmware::Uefi { secure_boot: false } => "UEFI (OVMF)".into(),
        }
    }
}

/// Was sich aus einer QEMU-Befehlszeile (oder einem start.sh) herauslesen lässt.
#[derive(Clone, Debug, Default)]
pub struct QemuArgs {
    pub name: Option<String>,
    pub proc_name: Option<String>,
    pub mem_mb: Option<u64>,
    pub cpus: Option<u32>,
    pub disks: Vec<DiskRef>,
    pub ports: Vec<PortFwd>,
    pub monitor: Option<PathBuf>,
    pub qmp: Option<PathBuf>,
    pub firmware: Firmware,
    pub ovmf_vars: Option<PathBuf>,
    pub accel: Option<String>,
    pub machine: Option<String>,
    pub cpu_model: Option<String>,
    pub display: Option<String>,
    pub vnc: Option<String>,
    pub pidfile: Option<PathBuf>,
    pub devices: Vec<String>,
    pub vga: Option<String>,
    pub tpm: bool,
}

/// Ein laufender QEMU-Prozess.
#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub comm: String,
    pub exe: String,
    pub cwd: PathBuf,
    pub cmdline: Vec<String>,
    pub args: QemuArgs,
    pub uptime_secs: u64,
    pub rss_kb: u64,
    pub threads: u32,
    pub cpu_percent: f32,
}

#[derive(Clone, Debug)]
pub struct Vm {
    /// Stabiler Schlüssel (z. B. "dir:/home/…/winserver2025")
    pub id: String,
    pub name: String,
    pub kind: VmKind,
    pub description: Option<String>,
    pub folder: Option<PathBuf>,
    pub vmctl: Option<PathBuf>,
    pub start_sh: Option<PathBuf>,
    pub conf: Option<PathBuf>,
    pub log: Option<PathBuf>,
    pub agents_md: Option<PathBuf>,
    pub credentials: Option<PathBuf>,
    pub ssh_key: Option<PathBuf>,
    pub ssh_known_hosts: Option<PathBuf>,
    pub snapshots_dir: Option<PathBuf>,
    /// Plattenabbilder (ohne CD-ROMs)
    pub disks: Vec<DiskRef>,
    pub isos: Vec<PathBuf>,
    /// Konfiguration aus start.sh / conf / xml (gilt, wenn die VM aus ist)
    pub cfg: QemuArgs,
    /// Eckdaten-Tabelle aus AGENTS.md
    pub facts: Vec<(String, String)>,
    /// Laufender Prozess, falls vorhanden
    pub proc: Option<ProcInfo>,
    /// CPU-Verlauf (Prozent, letzter Wert zuletzt)
    pub cpu_hist: Vec<f32>,
}

impl Vm {
    pub fn new(id: String, name: String, kind: VmKind) -> Self {
        Vm {
            id,
            name,
            kind,
            description: None,
            folder: None,
            vmctl: None,
            start_sh: None,
            conf: None,
            log: None,
            agents_md: None,
            credentials: None,
            ssh_key: None,
            ssh_known_hosts: None,
            snapshots_dir: None,
            disks: Vec::new(),
            isos: Vec::new(),
            cfg: QemuArgs::default(),
            facts: Vec::new(),
            proc: None,
            cpu_hist: Vec::new(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.proc.is_some()
    }

    /// Effektive Werte: laufender Prozess vor Konfiguration.
    pub fn args(&self) -> &QemuArgs {
        match &self.proc {
            Some(p) => &p.args,
            None => &self.cfg,
        }
    }

    pub fn mem_mb(&self) -> Option<u64> {
        self.args().mem_mb.or(self.cfg.mem_mb)
    }

    pub fn cpus(&self) -> Option<u32> {
        self.args().cpus.or(self.cfg.cpus)
    }

    pub fn ports(&self) -> &[PortFwd] {
        let a = self.args();
        if a.ports.is_empty() { &self.cfg.ports } else { &a.ports }
    }

    pub fn port_for(&self, guest: u16) -> Option<&PortFwd> {
        self.ports().iter().find(|p| p.guest_port == guest && p.proto == "tcp")
    }

    pub fn monitor(&self) -> Option<&PathBuf> {
        self.proc.as_ref().and_then(|p| p.args.monitor.as_ref())
    }

    pub fn firmware(&self) -> Firmware {
        let a = self.args();
        if a.firmware != Firmware::Unknown {
            a.firmware.clone()
        } else {
            self.cfg.firmware.clone()
        }
    }

    /// Kann die App diese VM starten?
    pub fn can_start(&self) -> bool {
        !self.is_running()
            && (self.vmctl.is_some() || self.start_sh.is_some() || self.kind == VmKind::Quickemu)
    }

    /// Grober Gast-Typ für die Details.
    pub fn os_hint(&self) -> &'static str {
        let hay = format!(
            "{} {} {}",
            self.name.to_lowercase(),
            self.description.clone().unwrap_or_default().to_lowercase(),
            self.folder
                .as_ref()
                .and_then(|f| f.file_name())
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        );
        if hay.contains("server") || hay.contains("ws20") {
            "Windows Server"
        } else if hay.contains("win") {
            "Windows"
        } else if ["ubuntu", "debian", "fedora", "arch", "linux", "gentoo", "nixos", "alpine"]
            .iter()
            .any(|k| hay.contains(k))
        {
            "Linux"
        } else if hay.contains("bsd") {
            "BSD"
        } else if hay.contains("mac") {
            "macOS"
        } else {
            ""
        }
    }
}

/// Ergebnis von `qemu-img info`.
#[derive(Clone, Debug, Default)]
pub struct DiskInfo {
    pub format: String,
    pub virtual_size: u64,
    pub actual_size: u64,
    pub backing_file: Option<String>,
    pub snapshots: Vec<Snapshot>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub name: String,
    pub vm_state_size: u64,
    pub date_sec: i64,
    /// Liegt eine passende UEFI-Variablen-Sicherung in snapshots/?
    pub has_vars_backup: bool,
}
