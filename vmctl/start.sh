#!/usr/bin/env bash
# Beispiel: eine Windows-VM unter QEMU/KVM starten (UEFI, NVMe, e1000e, Hyper-V-Enlightenments).
#
#   ./start.sh            normaler Start (im Hintergrund: vmctl start)
#   ./start.sh install    Start mit Installations-ISO (nur für die Erstinstallation)
#
# Anpassbar über Umgebungsvariablen, z. B.:  RAM=12G CPUS=10 ./start.sh
#   VM_NAME     Name der VM; wird als QEMU-Prozessname gesetzt (pgrep -x, siehe vmctl.conf)
#   ISO         Installations-ISO für den Modus "install"
#   UNATTEND_ISO  optionale Antwortdatei-ISO (z. B. für unaufgeführten Setup)
#   DISK        Plattendatei (wird bei Bedarf als leere qcow2 angelegt, 80G)
#   OVMF_CODE / OVMF_VARS  UEFI-Firmware; sonst übliche Pfade der Distributionen durchsucht
#   SSH_PORT / RDP_PORT    Portweiterleitungen auf 127.0.0.1 (müssen zu vmctl.conf passen)
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

VM_NAME="${VM_NAME:-$(basename "$PWD")}"
DISK="${DISK:-$PWD/disk.qcow2}"
RAM="${RAM:-8G}"
CPUS="${CPUS:-8}"
SSH_PORT="${SSH_PORT:-2222}"
RDP_PORT="${RDP_PORT:-33890}"
DISPLAY_OPT="${DISPLAY_OPT:-gtk}"

# UEFI-Firmware: erst Umgebungsvariablen, dann übliche Pfade der Distributionen
if [[ -z "${OVMF_CODE:-}" ]]; then
  for p in /usr/share/edk2-ovmf/OVMF_CODE.fd \
           /usr/share/OVMF/OVMF_CODE.fd \
           /usr/share/edk2/ovmf/OVMF_CODE.fd \
           /usr/share/edk2-x86_64-ovmf-code/OVMF_CODE.fd; do
    [[ -f "$p" ]] && OVMF_CODE="$p" && break
  done
fi
[[ -f "${OVMF_CODE:-}" ]] || { echo "UEFI-Firmware (OVMF_CODE.fd) nicht gefunden. Paket der Distribution installieren oder OVMF_CODE=/Pfad setzen." >&2; exit 1; }

# Pro VM eine eigene Datei für die UEFI-Variablen (Snapshots sichern sie mit)
if [[ ! -f OVMF_VARS.fd ]]; then
  OVMF_VARS_FOUND=""
  for p in "$(dirname "$OVMF_CODE")/OVMF_VARS.fd" \
           /usr/share/edk2-ovmf/OVMF_VARS.fd \
           /usr/share/OVMF/OVMF_VARS.fd \
           /usr/share/edk2/ovmf/OVMF_VARS.fd \
           /usr/share/edk2-x86_64-ovmf-code/OVMF_VARS.fd; do
    [[ -f "$p" ]] && OVMF_VARS_FOUND="$p" && break
  done
  [[ -n "$OVMF_VARS_FOUND" ]] || { echo "UEFI-Variablen (OVMF_VARS.fd) nicht gefunden." >&2; exit 1; }
  cp "$OVMF_VARS_FOUND" OVMF_VARS.fd
fi

# Platte bei erster Ausführung anlegen
if [[ ! -f "$DISK" ]]; then
  echo "Lege neue Platte an: $DISK (qcow2, 80G)"
  qemu-img create -f qcow2 "$DISK" 80G
fi

# Hyper-V-Enlightenments machen Windows unter KVM schneller
CPU="host,migratable=off,hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-vpindex,hv-runtime,hv-time,hv-synic,hv-stimer,hv-frequencies,hv-tlbflush,hv-ipi"

args=(
  -name "${VM_NAME},process=${VM_NAME}"
  -machine q35,accel=kvm
  -cpu "$CPU"
  -smp "$CPUS",sockets=1,cores="$CPUS",threads=1
  -m "$RAM"
  -rtc base=localtime
  # UEFI ohne Secure Boot
  -drive if=pflash,format=raw,unit=0,readonly=on,file="$OVMF_CODE"
  -drive if=pflash,format=raw,unit=1,file=OVMF_VARS.fd
  # NVMe und e1000e haben Windows-Bordtreiber -> keine VirtIO-Treiber nötig
  -drive if=none,id=hd0,file="$DISK",format=qcow2,cache=none,discard=unmap,detect-zeroes=unmap
  -device nvme,drive=hd0,serial=DISK01,bootindex=0
  -netdev user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22,hostfwd=tcp:127.0.0.1:${RDP_PORT}-:3389
  -device e1000e,netdev=net0
  -device qemu-xhci -device usb-tablet
  -vga std -global VGA.vgamem_mb=64
  -display "$DISPLAY_OPT"
  -monitor unix:monitor.sock,server,nowait
  -pidfile qemu.pid
)

if [[ "${1:-}" == install ]]; then
  [[ -n "${ISO:-}" && -f "$ISO" ]] || { echo "Für den Modus install eine ISO setzen:  ISO=/Pfad/zum.iso ./start.sh install" >&2; exit 1; }
  args+=(
    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$ISO"
    -device ide-cd,drive=cd0,bus=ide.0,bootindex=1
  )
  if [[ -n "${UNATTEND_ISO:-}" ]]; then
    [[ -f "$UNATTEND_ISO" ]] || { echo "UNATTEND_ISO nicht gefunden: $UNATTEND_ISO" >&2; exit 1; }
    args+=(
      -drive if=none,id=cd1,media=cdrom,readonly=on,file="$UNATTEND_ISO"
      -device ide-cd,drive=cd1,bus=ide.1
    )
  fi
fi

exec qemu-system-x86_64 "${args[@]}"
