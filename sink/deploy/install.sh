#!/bin/sh
# quasar-sink: install, upgrade or remove the service (Linux: OpenRC or systemd).
#
#   curl -fsSL https://github.com/extoor/audiocore/releases/latest/download/install.sh | sh
#   curl -fsSL …/install.sh | sh -s -- --enable --device hw:CARD=DAC,DEV=0
#
# Options: --enable (start at boot, and now), --device <ALSA device> (auto: a USB DAC, else hw:0,0), --dsd native|dop|pcm|auto,
# --port <port>, --name <mDNS name> (<name>.local; auto: quasar-<host>; off), --alias <short name in the player>, --version <x.y.z> (another release), --uninstall, --dry-run (the plan only).
#
# What it does, as root: the program to /usr/local/bin/quasar-sink (the one there kept as
# quasar-sink.prev), the user `quasar` (group `audio`), the settings /etc/conf.d/quasar-sink
# (OpenRC) or /etc/default/quasar-sink (systemd) — kept if there —, its own key and the players
# it knows /var/lib/quasar-sink (0700, the user's; kept if there), a pairing token
# /etc/quasar-sink/token (kept if there; 0600, the user's), the service (supervise-daemon /
# systemd) and its log /var/log/quasar-sink.log (OpenRC; systemd: the journal). Nothing of
# other players is touched. The program comes only from this repository's releases, over
# HTTPS, and only with the SHA-256 written here by the release.
#
# Everything is in one function called on the last line: a download cut short runs nothing.

main() {
    set -eu
    umask 022

    # written by the release workflow
    VERSION="@VERSION@"
    SHA_ARM64="@SHA_ARM64@"
    SHA_AMD64="@SHA_AMD64@"

    REPO="https://github.com/extoor/audiocore"
    BIN=/usr/local/bin/quasar-sink
    ETC=/etc/quasar-sink
    STATE=/var/lib/quasar-sink
    TOKEN=$ETC/token
    LOG=/var/log/quasar-sink.log
    USER_NAME=quasar

    enable=no
    uninstall=no
    dry=no
    device=""
    dsd=""
    port=""
    name=""
    alias=""
    alias_set=no
    while [ $# -gt 0 ]; do
        case "$1" in
            --enable) enable=yes ;;
            --uninstall) uninstall=yes ;;
            --dry-run) dry=yes ;;
            --device) device="${2:?--device: нужно значение}"; shift ;;
            --dsd) dsd="${2:?--dsd: нужно значение}"; shift ;;
            --port) port="${2:?--port: нужно значение}"; shift ;;
            --name) name="${2:?--name: нужно значение}"; shift ;;
            --alias) alias="${2?--alias: нужно значение}"; alias_set=yes; shift ;;
            --version) VERSION="${2:?--version: нужно значение}"; SHA_ARM64=""; SHA_AMD64=""; shift ;;
            -h|--help)
                say "install.sh [--enable] [--device auto|<ALSA>] [--dsd native|dop|pcm|auto] [--port <порт>] [--name <имя>] [--alias <имя>]"
                say "           [--version <x.y.z>] [--uninstall] [--dry-run]"
                return 0 ;;
            *) fail "лишний аргумент: $1" ;;
        esac
        shift
    done
    case "$dsd" in ""|native|dop|pcm|auto) ;; *) fail "--dsd: native, dop, pcm или auto" ;; esac
    case "$port" in ""|*[!0-9]*) [ -z "$port" ] || fail "--port: число" ;; esac
    case "$device" in *[!A-Za-z0-9:,=_.-]*) fail "--device: auto, hw:<карта>,<устройство> или hw:CARD=<имя>,DEV=<n>" ;; esac
    case "$name" in *[!a-z0-9-]*) fail "--name: a–z, 0–9 и «-», или auto, off" ;; esac
    # written inside double quotes of the settings: none of the shell's own characters
    case "$alias" in *[\"\\\$\`\|\<\>\&]*) fail "--alias: без \" \\ \$ \` | < > &" ;; esac
    # bytes, not letters (a shell may count either): the program checks the 24 letters itself
    [ "${#alias}" -le 96 ] || fail "--alias: до 24 знаков"
    case "$VERSION" in *[!0-9.]*|"") fail "--version: x.y.z" ;; esac

    [ "$(uname -s)" = Linux ] || fail "только Linux"
    case "$(uname -m)" in
        aarch64|arm64) arch=arm64; sha=$SHA_ARM64 ;;
        x86_64|amd64) arch=amd64; sha=$SHA_AMD64 ;;
        *) fail "нет сборки для $(uname -m)" ;;
    esac
    if [ -d /run/systemd/system ]; then
        init=systemd
        conf=/etc/default/quasar-sink
    elif command -v openrc-run >/dev/null 2>&1 || [ -x /sbin/openrc-run ]; then
        init=openrc
        conf=/etc/conf.d/quasar-sink
    else
        fail "нет ни OpenRC, ни systemd"
    fi
    [ "$(id -u)" -eq 0 ] || [ "$dry" = yes ] || fail "нужен root (sudo sh, или от root)"

    if [ "$uninstall" = yes ]; then
        say "Удалю quasar-sink ($init): службу, $BIN (и .prev), $conf, $ETC (с токеном), $STATE (с известными плеерами), $LOG, пользователя $USER_NAME."
        [ "$dry" = yes ] && return 0
        remove
        say "Удалено."
        return 0
    fi

    url="$REPO/releases/download/sink-v$VERSION/quasar-sink-linux-$arch"
    say "quasar-sink $VERSION ($arch, $init):"
    say "  программа   $BIN  ← $url"
    if [ -e "$BIN" ]; then say "              (прежняя → $BIN.prev)"; fi
    say "  пользователь $USER_NAME (группа audio)"
    if [ -e "$conf" ]; then say "  настройки   $conf (есть — не трогаю${device:+, кроме устройства}${dsd:+, DSD}${port:+, порта}${name:+, имени})"
    else say "  настройки   $conf"; fi
    if [ -e "$TOKEN" ]; then say "  токен       $TOKEN (есть — не трогаю)"
    else say "  токен       $TOKEN (новый)"; fi
    say "  состояние   $STATE (свой ключ, известные плееры$( [ -e "$STATE" ] && echo '; есть — не трогаю' ))"
    say "  служба      quasar-sink ($init)$( [ "$enable" = yes ] && echo ', в автозапуск и запуск' )"
    [ "$dry" = yes ] && return 0

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT INT TERM
    fetch "$url" "$tmp/quasar-sink"
    if [ -z "$sha" ]; then
        fetch "$REPO/releases/download/sink-v$VERSION/SHA256SUMS" "$tmp/SHA256SUMS"
        sha=$(awk -v f="quasar-sink-linux-$arch" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
    fi
    got=$(sha256 "$tmp/quasar-sink")
    [ -n "$sha" ] && [ "$got" = "$sha" ] || fail "сумма SHA-256 не та: $got (ждал ${sha:-?})"
    # next to its place (/tmp may forbid running programs), tried before it goes there
    cp "$tmp/quasar-sink" "$BIN.new"
    chmod 0755 "$BIN.new"
    "$BIN.new" --version >/dev/null || { rm -f "$BIN.new"; fail "программа не запускается здесь"; }

    running=no
    if [ "$init" = openrc ]; then
        rc-service quasar-sink status >/dev/null 2>&1 && running=yes
    else
        systemctl is-active --quiet quasar-sink 2>/dev/null && running=yes
    fi

    # the program (atomic: the new file renamed over the old one)
    if [ -e "$BIN" ]; then cp -p "$BIN" "$BIN.prev"; fi
    mv -f "$BIN.new" "$BIN"

    # the user: in `audio` for the device (on GentooPlayer `audio` also has rtprio)
    if ! id "$USER_NAME" >/dev/null 2>&1; then
        if command -v useradd >/dev/null 2>&1; then
            useradd --system --no-create-home --home-dir /var/empty \
                --shell /sbin/nologin --user-group --groups audio "$USER_NAME"
        else
            addgroup -S "$USER_NAME" 2>/dev/null || true
            adduser -S -D -H -h /var/empty -s /sbin/nologin -G "$USER_NAME" "$USER_NAME"
            addgroup "$USER_NAME" audio
        fi
    fi

    # the token: only the service's user reads it (the folder is open: the service runs
    # in the group `audio`, not its own)
    mkdir -p "$ETC"
    chmod 0755 "$ETC"
    if [ ! -s "$TOKEN" ]; then
        "$BIN" token --new "$TOKEN" >/dev/null
    fi
    chown "$USER_NAME:$USER_NAME" "$TOKEN"
    chmod 0600 "$TOKEN"
    # its own key and the players it knows: the service writes there
    mkdir -p "$STATE"
    chown "$USER_NAME:$USER_NAME" "$STATE"
    chmod 0700 "$STATE"

    # the settings: written once, then the owner's (only what was asked for is changed)
    if [ ! -e "$conf" ]; then
        write_conf "$conf" "${device:-auto}" "${dsd:-auto}" "${port:-7700}" "${name:-auto}" "$init" "$alias"
    else
        if [ -n "$device" ]; then set_var "$conf" QS_DEVICE "$device"; fi
        if [ -n "$dsd" ]; then set_var "$conf" QS_DSD "$dsd"; fi
        if [ -n "$port" ]; then set_var "$conf" QS_PORT "$port"; fi
        if [ -n "$name" ]; then set_var "$conf" QS_MDNS "$name"; fi
        if [ "$alias_set" = yes ]; then set_var "$conf" QS_ALIAS "$alias"; fi
    fi

    if [ "$init" = openrc ]; then
        write_openrc /etc/init.d/quasar-sink
        if [ "$enable" = yes ]; then
            rc-update add quasar-sink default >/dev/null
        fi
        if [ "$running" = yes ]; then rc-service quasar-sink restart
        elif [ "$enable" = yes ]; then rc-service quasar-sink start; fi
    else
        write_systemd /etc/systemd/system/quasar-sink.service
        systemctl daemon-reload
        if [ "$enable" = yes ]; then systemctl enable --quiet quasar-sink; fi
        if [ "$running" = yes ]; then systemctl restart quasar-sink
        elif [ "$enable" = yes ]; then systemctl start quasar-sink; fi
    fi

    say "Готово: $("$BIN" --version)."
    if [ "$running" = no ] && [ "$enable" = no ]; then
        if [ "$init" = openrc ]; then say "Запуск: rc-service quasar-sink start; в автозапуск: rc-update add quasar-sink default"
        else say "Запуск: systemctl start quasar-sink; в автозапуск: systemctl enable quasar-sink"; fi
    fi
    say "Токен для плеера: cat $TOKEN (от root)."
}

say() { printf '%s\n' "$*"; }
fail() { printf 'quasar-sink install: %s\n' "$*" >&2; exit 1; }

# HTTPS only, redirects too
fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL -o "$2" "$1" || fail "не скачивается: $1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1" || fail "не скачивается: $1"
    else
        fail "нужен curl или wget"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else openssl dgst -sha256 -r "$1" | cut -d' ' -f1; fi
}

write_conf() {
    {
        echo "# quasar-sink: the service's settings (kept by install.sh on upgrades)"
        echo "# the ALSA device: auto — a USB DAC, else hw:0,0 (looked up at each opening); quasar-sink devices lists them"
        echo "QS_DEVICE=\"$2\""
        echo "# DSD: native, dop, pcm, or auto (native when the device takes it, else DoP, else PCM)"
        echo "QS_DSD=\"$3\""
        echo "# the port the player connects to (WebSocket)"
        echo "QS_PORT=\"$4\""
        echo "# the name it answers for by mDNS, <name>.local (IPv4 and IPv6): auto — quasar-<host>; off"
        echo "QS_MDNS=\"$5\""
        echo "# a short name for the player (\"Pi\"), shown instead of the mDNS name; empty: none"
        echo "QS_ALIAS=\"$7\""
        echo "# more keys of quasar-sink serve; --no-auto-token: the browser extension no longer takes the"
        echo "# token by itself from the local network (a shared or guest network) — it is pasted by hand"
        echo "QS_OPTIONS=\"\""
        if [ "$6" = openrc ]; then
            echo "# real-time priority for the audio thread (45) and the writer into the device (47)"
            echo 'rc_ulimit="-r 50"'
        fi
    } > "$1"
    chmod 0644 "$1"
}

set_var() {
    if grep -q "^$2=" "$1"; then
        sed -i "s|^$2=.*|$2=\"$3\"|" "$1"
    else
        echo "$2=\"$3\"" >> "$1"
    fi
}

write_openrc() {
    cat > "$1" <<'EOF'
#!/sbin/openrc-run
# quasar-sink: the site's player to the DAC, bit for bit (written by install.sh)

description="quasar-sink: the site's player to the DAC, bit for bit"
: "${QS_DEVICE:=auto}"
: "${QS_DSD:=auto}"
: "${QS_PORT:=7700}"
: "${QS_MDNS:=auto}"
: "${QS_OPTIONS:=}"
# the alias goes to the program as it is (spaces and all): read by itself from QS_ALIAS
export QS_ALIAS
command=/usr/local/bin/quasar-sink
command_args="serve --listen [::]:${QS_PORT} --device ${QS_DEVICE} --dsd ${QS_DSD} --mdns ${QS_MDNS} --token-file /etc/quasar-sink/token ${QS_OPTIONS}"
command_user="quasar:audio"
supervisor=supervise-daemon
respawn_delay=2
respawn_max=10
respawn_period=60
output_log=/var/log/quasar-sink.log
error_log=/var/log/quasar-sink.log
export NO_COLOR=1

depend() {
    need localmount
    after net alsasound
    # avahi, if it runs, answers for the machine's own name; ours is another
    use avahi-daemon
}

start_pre() {
    checkpath -f -o quasar:audio -m 0640 /var/log/quasar-sink.log
}
EOF
    chmod 0755 "$1"
}

write_systemd() {
    cat > "$1" <<'EOF'
# quasar-sink: the site's player to the DAC, bit for bit (written by install.sh)
[Unit]
Description=quasar-sink: the site's player to the DAC, bit for bit
After=network.target sound.target

[Service]
Environment=QS_DEVICE=auto QS_DSD=auto QS_PORT=7700 QS_MDNS=auto QS_ALIAS= QS_OPTIONS= NO_COLOR=1
EnvironmentFile=-/etc/default/quasar-sink
ExecStart=/usr/local/bin/quasar-sink serve --listen [::]:${QS_PORT} --device ${QS_DEVICE} --dsd ${QS_DSD} --mdns ${QS_MDNS} --token-file /etc/quasar-sink/token $QS_OPTIONS
User=quasar
Group=audio
LimitRTPRIO=50
Restart=on-failure
RestartSec=2
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadOnlyPaths=/etc/quasar-sink
ReadWritePaths=/var/lib/quasar-sink

[Install]
WantedBy=multi-user.target
EOF
    chmod 0644 "$1"
}

remove() {
    if [ "$init" = openrc ]; then
        rc-service quasar-sink stop >/dev/null 2>&1 || true
        rc-update del quasar-sink >/dev/null 2>&1 || true
        rm -f /etc/init.d/quasar-sink
    else
        systemctl disable --now --quiet quasar-sink 2>/dev/null || true
        rm -f /etc/systemd/system/quasar-sink.service
        systemctl daemon-reload
    fi
    rm -f "$BIN" "$BIN.prev" "$BIN.new" "$conf" "$LOG"
    rm -rf "$ETC" "$STATE"
    if id "$USER_NAME" >/dev/null 2>&1; then
        if command -v userdel >/dev/null 2>&1; then userdel "$USER_NAME" 2>/dev/null || true
        else deluser "$USER_NAME" 2>/dev/null || true; fi
    fi
}

main "$@"
