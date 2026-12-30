#!/usr/bin/env bash
# Run by build-deb.sh, inside its container: builds Okapi's three binaries and
# puts them, with the files of packaging/linux, in a package under /output.
# HELPER and POLICY are the paths install-helper.sh installs too, APP_ID the
# interface's and TIMER the one Okapi looks for; tests check they agree.
set -euo pipefail

readonly HELPER=/usr/libexec/okapi/okapi-helper
readonly POLICY=/usr/share/polkit-1/actions/io.github.cryborg.okapi.policy
readonly APP_ID=io.github.cryborg.Okapi
readonly TIMER=/usr/lib/systemd/user/okapi-automatic.timer
# What winit, glutin and wayland-sys open at run time, which dpkg-shlibdeps
# cannot see in the binary.
readonly OPENED_AT_RUN_TIME="libegl1, libgl1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0"

readonly sources=/okapi
readonly linux="$sources/packaging/linux"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$sources/Cargo.toml")
readonly version
if [[ -z $version ]]; then
    echo "$sources/Cargo.toml names no version." >&2
    exit 1
fi

cargo build --release --locked --manifest-path "$sources/Cargo.toml" \
    --package okapi-app --package okapi --package okapi-helper
readonly built="$CARGO_TARGET_DIR/release"

work=$(mktemp -d)
readonly work
trap 'rm -rf -- "$work"' EXIT
readonly root="$work/root"

install -D --mode=0755 --strip "$built/okapi-app" "$root/usr/bin/okapi-app"
install -D --mode=0755 --strip "$built/okapi" "$root/usr/bin/okapi"
install -D --mode=0755 --strip "$built/okapi-helper" "$root$HELPER"
readonly binaries=("$root/usr/bin/okapi-app" "$root/usr/bin/okapi" "$root$HELPER")
# A path of whoever built it would go to everyone who installs it.
for binary in "${binaries[@]}"; do
    status=0
    grep --text --only-matching --max-count=5 '/home/[[:print:]]*' "$binary" >&2 || status=$?
    # 1 alone says nothing was found; an error of grep's packages nothing.
    if [[ $status -ne 1 ]]; then
        echo "$binary names a home directory, or cannot be read (above): not packaged." >&2
        exit 1
    fi
done

install -D --mode=0644 "$linux/${POLICY##*/}" "$root$POLICY"
install -D --mode=0644 "$linux/$APP_ID.desktop" "$root/usr/share/applications/$APP_ID.desktop"
install -D --mode=0644 "$sources/crates/app/assets/okapi-icon.svg" \
    "$root/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
readonly units=${TIMER%/*}
readonly timer=${TIMER##*/}
install -D --mode=0644 --target-directory="$root$units" "$linux/$timer" "$linux/${timer%.timer}.service"
# This link alone turns the timer on, in every session opened from then on.
install -d "$root$units/timers.target.wants"
ln --symbolic "../$timer" "$root$units/timers.target.wants/$timer"
install -d "$root/usr/share/doc/okapi"
cat "$sources/LICENSE" "$sources/THIRD_PARTY_NOTICES" \
    "$sources/crates/app/THIRD_PARTY_NOTICES" \
    "$sources/crates/cli/CRATES_NOTICES" "$sources/crates/app/CRATES_NOTICES" \
    > "$root/usr/share/doc/okapi/copyright"

# dpkg-shlibdeps only runs beside a debian/control.
install -D /dev/null "$work/debian/control"
linked=$(cd -- "$work" && dpkg-shlibdeps -O "${binaries[@]/#/-e}")
readonly linked
installed_size=$(du --summarize --apparent-size --block-size=1K "$root" | cut --fields=1)
readonly installed_size

install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: okapi
Version: $version
Architecture: amd64
Maintainer: Cryborg <Cryborg@users.noreply.github.com>
Installed-Size: $installed_size
Depends: ${linked#shlibs:Depends=}, $OPENED_AT_RUN_TIME, pkexec
Recommends: packagekit
Section: utils
Priority: optional
Homepage: https://github.com/Cryborg/okapi
Description: system cleaner and maintenance tool
 Okapi finds the caches, logs and leftovers that take up space and removes
 those you choose. It also shows what fills the disk, finds duplicates,
 large files and old downloads, uninstalls applications and installs updates.
CONTROL
(cd -- "$root" && find usr -type f -exec md5sum {} + | LC_ALL=C sort --key=2) > "$work/md5sums"
install --mode=0644 "$work/md5sums" "$root/DEBIAN/md5sums"
chmod --recursive u=rwX,go=rX "$root"

readonly package="okapi_${version}_amd64.deb"
# Built aside, then renamed: never half a package under its name.
dpkg-deb --root-owner-group -Zxz --build "$root" "/output/$package.partial"
mv -- "/output/$package.partial" "/output/$package"
echo "Built target/deb/$package."
