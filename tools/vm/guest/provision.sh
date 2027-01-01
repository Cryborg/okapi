#!/usr/bin/env bash
# Run once, as root, on the first boot of the base image: turns the cloud image
# of Ubuntu or Debian (by cloud-init), or Linux Mint as its installer leaves it
# (by `mint_install.py`'s unit), into the desktop Okapi is tested on. The
# accounts already exist. Arguments: the desktop, by its name in
# `okapivm/desktop.py`, the account logged in automatically, the other human
# account, the line that says it all went, the sessions' locale.
set -euxo pipefail

readonly desktop=$1
readonly admin=$2
readonly other=$3
readonly marker=$4
readonly locale=$5
export DEBIAN_FRONTEND=noninteractive

# shellcheck source=/dev/null
. /etc/os-release
case "$ID $desktop" in
    "ubuntu GNOME")
        packages=(ubuntu-desktop-minimal language-pack-fr language-pack-gnome-fr gnome-terminal wl-clipboard)
        gdm_configuration=/etc/gdm3/custom.conf
        ;;
    "debian GNOME")
        packages=(gnome-core locales gnome-terminal wl-clipboard)
        gdm_configuration=/etc/gdm3/daemon.conf
        ;;
    "ubuntu Plasma")
        # Beyond the metapackage, what Kubuntu only recommends, and dconf, where
        # the accessibility bus reads that it is on.
        packages=(kubuntu-desktop language-pack-fr konsole dolphin kio-extras policykit-desktop-privileges
            libglib2.0-bin dconf-cli dconf-gsettings-backend wl-clipboard)
        ;;
    "linuxmint Cinnamon")
        # The desktop is there, as its installer left it.
        packages=(openssh-server xclip)
        ;;
    *)
        echo "no $desktop known for $ID" >&2
        exit 1
        ;;
esac

set_up_gnome() {
    # Only once gdm3 is installed: written before, it is a changed conffile and
    # dpkg stops on its question.
    cat > "$gdm_configuration" <<EOF
[daemon]
AutomaticLoginEnable=true
AutomaticLogin=$admin
EOF

    if [ "$ID" = ubuntu ]; then
        # Ubuntu 24.04 opens its updates and its next release over the application a
        # scenario drives, and takes the keyboard from it.
        rm -f /etc/xdg/autostart/update-notifier.desktop
        systemctl --global mask update-notifier-release.path
    else
        # Software refreshes APT's lists through PackageKit as the session opens,
        # and holds their lock against the scenarios.
        rm -f /etc/xdg/autostart/org.gnome.Software.desktop
    fi

    # No first-run assistant.
    local account
    for account in "$admin" "$other"; do
        install -d --owner="$account" --group="$account" "/home/$account/.config"
        install --owner="$account" --group="$account" --mode=0644 /dev/null \
            "/home/$account/.config/gnome-initial-setup-done"
    done
}

set_up_plasma() {
    # Read after Kubuntu's 20-kubuntu.conf, which names no user.
    cat > /etc/sddm.conf.d/90-okapi-vm.conf <<EOF
[Autologin]
User=$admin
Session=plasma
EOF

    # No lock, blank screen nor sleep: /etc/xdg comes before Kubuntu's defaults.
    kwriteconfig6 --file /etc/xdg/kscreenlockerrc --group Daemon --key Autolock --type bool false
    local key
    for key in DimDisplayWhenIdle TurnOffDisplayWhenIdle; do
        kwriteconfig6 --file /etc/xdg/powerdevilrc --group AC --group Display --key "$key" --type bool false
    done
    kwriteconfig6 --file /etc/xdg/powerdevilrc --group AC --group SuspendAndShutdown --key AutoSuspendAction 0
    # « Do not disturb », until a date no scenario's clock reaches.
    kwriteconfig6 --file /etc/xdg/plasmanotifyrc --group DoNotDisturb --key Until 2099,1,1,0,0,0
    chmod 0644 /etc/xdg/kscreenlockerrc /etc/xdg/powerdevilrc /etc/xdg/plasmanotifyrc
}

set_up_cinnamon() {
    # No welcome window, as once its box « at startup » is unchecked. The
    # installer already chose the account that logs in by itself.
    local account
    for account in "$admin" "$other"; do
        install -d --owner="$account" --group="$account" \
            "/home/$account/.linuxmint" "/home/$account/.linuxmint/mintwelcome"
        install --owner="$account" --group="$account" --mode=0644 /dev/null \
            "/home/$account/.linuxmint/mintwelcome/norun.flag"
    done
}

# Runs would otherwise race these against the tests (a locked dpkg, an APT
# cache filled or emptied behind the Cleaner's back).
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer
if systemctl cat unattended-upgrades.service > /dev/null 2>&1; then
    systemctl disable --now unattended-upgrades.service
fi

apt-get update
# Without recommends: a desktop session and what the tests drive, not the
# whole desktop (office suite, Firefox snap...).
apt-get install --yes --no-install-recommends \
    "${packages[@]}" \
    at-spi2-core python3-gi gir1.2-atspi-2.0 \
    orca \
    packagekit \
    flatpak \
    docker.io \
    libpam-tmpdir \
    auditd \
    bindfs \
    dosfstools exfatprogs \
    dpkg-dev apt-utils \
    gnupg \
    nfs-kernel-server
# The kernel of the 24.04 cloud image leaves exFAT to a package of its own.
modprobe --dry-run exfat || apt-get install --yes --no-install-recommends "linux-modules-extra-$(uname -r)"
apt-get clean

# pam_tmpdir moves every session's TMPDIR: off by default, a scenario turns it
# on (`pam-auth-update --enable tmpdir`) and restarts the session.
pam-auth-update --package --remove tmpdir

# A Flathub application with its runtime, and a second runtime nothing uses.
flatpak remote-add --system --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --system --noninteractive flathub io.mpv.Mpv
used=$(flatpak info --system --show-runtime io.mpv.Mpv)
# Refs listed carry their kind; older branches only with --all.
orphan=$(flatpak remote-ls --system --all --runtime --columns=ref flathub \
    | grep "^runtime/org.freedesktop.Platform/x86_64/" | grep -v "^runtime/$used\$" | sort -V | tail -n 1)
flatpak install --system --noninteractive flathub "$orphan"

case "$desktop" in
    GNOME) set_up_gnome ;;
    Plasma) set_up_plasma ;;
    Cinnamon) set_up_cinnamon ;;
esac

case "$ID" in
    ubuntu)
        # ubuntu-settings gives the network to NetworkManager, which nothing installs
        # here: Ubuntu 24.04 then starts without any.
        cat > /etc/netplan/90-okapi-vm.yaml <<EOF
network:
  version: 2
  renderer: networkd
EOF
        chmod 0600 /etc/netplan/90-okapi-vm.yaml
        ;;
    debian)
        # Its cloud image has no locale but C, and cloud-init cannot make one
        # without the package.
        sed --in-place "s/^# *\($locale UTF-8\)\$/\1/" /etc/locale.gen
        locale-gen
        update-locale "LANG=$locale"
        ;;
esac

dconf update
systemctl set-default graphical.target

# The base is provisioned once; the runs boot overlays without a seed.
if [ -d /etc/cloud ]; then
    touch /etc/cloud/cloud-init.disabled
fi
echo "$marker" > /dev/ttyS0
