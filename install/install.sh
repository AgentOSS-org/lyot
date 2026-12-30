#!/bin/sh
# Installs signed Lyot programs on Linux (glibc, x86_64 or ARM64) and macOS.
# Needs curl, tar, gzip and OpenSSH ssh-keygen -Y verify. Run with --help for the options.
set -eu
# Unix time in milliseconds. A Mac may not show parts of a second. Without date there is no time to show.
now_ms() {
    now=$(date +%s%N 2>/dev/null) || now=""
    case "$now" in
        "" | *[!0-9]*) printf '%s000' "$(date +%s 2>/dev/null || echo 0)" ;;
        *) printf '%s' "$((now / 1000000))" ;;
    esac
}
# First, because the card says how long everything took.
STARTED=$(now_ms)
# The card belongs to the person, so it gets their language and file modes back.
their_umask=$(umask) their_locale=${LC_ALL:-${LC_CTYPE:-${LANG:-}}}
umask 077
LC_ALL=C
export LC_ALL
unset CDPATH TAR_OPTIONS
# Public release keys maintained by AgentOSS sync-signers.sh.
ALLOWED_SIGNERS_CONTENT='release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMrdSYLBZWaQgO4WOl00abt04bTMEe2we2Z8uOQH/rYv/XVSTiK42z2TlhLn3ZYpcekBecAFqTJuVkOJ5JvOvLU=
release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPgbvJxlLB1rXyDaTJ2s2CBWQrOzMBv7tqCkdUP9Eo9whoEuFv6HIR+iTS2xruaj7oGCwD0fZz81Mxs/HSFnjiM='
HOST="https://get.lyot.dev"
RECEIPT=".lyot-install.json"
# Seconds without progress before a download counts as stuck, and seconds to wait for another run.
STALL=30
LOCK_WAIT=120
work="" stage="" changed="" first=0 carded=0

usage() {
    cat <<'EOF'
usage: install.sh [--bin-dir DIR] [--version VERSION] [--print-latest]
                  [--no-run-demo] [--uninstall [--purge]]

Install signed Lyot programs on Linux (glibc, x86_64 or ARM64) or macOS.

  --bin-dir DIR      where to put lyot and lyot-server (default: ~/.local/bin)
  --version VERSION  latest or a listed vX.Y.Z tag (default: latest)
  --print-latest     print the newest signed version without installing it
  --no-run-demo      show no card and no demo hint
  --uninstall        remove only unchanged managed programs
  --purge            with --uninstall: also remove saved filters, history and
                     the agent guides that you did not edit
  -h, --help         show this help
EOF
}

die() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

wrong() {
    usage >&2
    printf 'error: %s\n' "$1" >&2
    exit 2
}

need() {
    command -v "$1" >/dev/null 2>&1 || die "needs $1. Install it, then run this again."
}

digest() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum < "$1"
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 < "$1"
    else
        openssl dgst -sha256 -r < "$1"
    fi | cut -c 1-64
}

# As a person has to type it in a shell.
quoted() {
    case "$1" in
        *[!A-Za-z0-9@%+=:,./_-]*) printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\"'\"'/g")" ;;
        *) printf '%s' "$1" ;;
    esac
}

same() {
    # shellcheck disable=SC3013 # In POSIX since 2024, and in every sh here.
    [ "$1" -ef "$2" ]
}

# Everything this run made goes away again, and a swap that did not finish is undone.
cleanup() {
    status=$?
    trap - EXIT
    trap '' HUP INT TERM
    for name in $changed; do
        if [ ! -e "$stage/old-$name" ]; then
            rm -f "${bin_dir:?}/${name:?}"
        elif ! same "$stage/old-$name" "$bin_dir/$name" && ! mv -f "$stage/old-$name" "$bin_dir/$name"; then
            printf 'error: could not put %s back. The previous one is %s\n' \
                "$bin_dir/$name" "$stage/old-$name" >&2
            keep=1
        fi
    done
    [ -z "$stage" ] || [ -n "${keep:-}" ] || rm -rf "${stage:?}"
    [ -z "$work" ] || rm -rf "${work:?}"
    exit "$status"
}

platform() {
    case "$(uname -s) $(uname -m)" in
        "Linux x86_64")
            has_glibc || die "requires Linux with glibc on x86_64 or ARM64, or macOS"
            target=x86_64-unknown-linux-gnu
            ;;
        "Linux aarch64" | "Linux arm64")
            has_glibc || die "requires Linux with glibc on x86_64 or ARM64, or macOS"
            target=aarch64-unknown-linux-gnu
            ;;
        "Darwin arm64") target=aarch64-apple-darwin ;;
        "Darwin x86_64")
            target=x86_64-apple-darwin
            # Under Rosetta an Apple silicon Mac calls itself x86_64.
            [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" != 1 ] || target=aarch64-apple-darwin
            ;;
        MINGW* | MSYS* | CYGWIN*) die "on Windows, run this in PowerShell: irm $HOST/install.ps1 | iex" ;;
        *) die "requires Linux with glibc on x86_64 or ARM64, or macOS" ;;
    esac
    archive="lyot-$target.tar.gz"
}

has_glibc() {
    if command -v getconf >/dev/null 2>&1; then
        case "$(getconf GNU_LIBC_VERSION 2>/dev/null)" in
            glibc*) return 0 ;;
            *) return 1 ;;
        esac
    fi
    [ -e /lib64/ld-linux-x86-64.so.2 ] || [ -e /lib/ld-linux-aarch64.so.1 ]
}

# Downloads files into $work over one connection, which saves a slow link several trips. Each
# argument is "PATH SECONDS BYTES". A file fails after so many seconds, after $STALL seconds
# without progress, and when it would grow past so many bytes. The first failure ends it all.
fetch() {
    wanted=$# most=0 begin="-q --fail-early" reached=${1%% *}
    for want in "$@"; do
        path=${want%% *} limits=${want#* }
        seconds=${limits% *} bytes=${limits#* }
        [ "$bytes" -le "$most" ] || most=$bytes
        # shellcheck disable=SC2086 # Two options at the start, then one.
        set -- "$@" $begin
        # The staging verifier rewrites HOST only in its disposable copy.
        if [ "$HOST" = "https://staging-get.lyot.dev" ]; then
            facts "$HOME/.curlrc"
            case "${CURL_HOME:-} $owner $mode" in
                "$HOME $(id -u) -rw-------" | "$HOME $(id -u) -rw-------"[.@]) ;;
                *) die "expected private staging config" ;;
            esac
            set -- "$@" --config "$HOME/.curlrc"
        fi
        # Options after --next count only for the next file, so each file names all of its own.
        set -- "$@" -fsS --proto =https --tlsv1.2 -o "$work/${path##*/}" --connect-timeout 10 \
            --max-time "$seconds" --speed-time "$STALL" --speed-limit 100 --max-filesize "$bytes" \
            -w '%{url_effective}\n' "$HOST/$path"
        begin=--next
    done
    shift "$wanted"
    # An older curl only counts the bytes when the server states the length. The limit of the
    # shell holds for every curl. Without the trap, the system would end curl with a core dump.
    (
        command trap '' XFSZ 2>/dev/null || :
        ulimit -f "$(((most + 511) / 512))" 2>/dev/null || :
        exec curl "$@"
    ) > "$work/reached" || {
        # curl names each file when it is done with it, so the last one is the one that failed.
        while IFS= read -r url; do reached=${url#"$HOST/"}; done < "$work/reached"
        die "cannot download $reached from ${HOST#https://}. Nothing changed. Check your connection, then try again."
    }
}

# The lists and their signatures are small. Four megabytes is room for thousands of releases.
SMALL=4194304
verify() {
    ssh-keygen -Y verify -f "$work/signers" -I release@agentoss.org -n agentoss-release \
        -s "$work/${1##*/}.sig" < "$work/${1##*/}" >/dev/null ||
        die "the signature on $1 is not valid. Nothing changed. Try again later. If it keeps happening, report it to security@lyot.dev."
}

is_tag() {
    case "$1" in *[!0-9A-Za-z.-]*) return 1 ;; esac
    printf '%s\n' "$1" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
}

# Whether tag $1 is an older release than tag $2. A trial such as v1.2.0-rc.1 comes before v1.2.0.
older() {
    one=${1#v} two=${2#v}
    IFS=. read -r a1 b1 c1 <<EOF
${one%%-*}
EOF
    IFS=. read -r a2 b2 c2 <<EOF
${two%%-*}
EOF
    for pair in "$a1 $a2" "$b1 $b2" "$c1 $c2"; do
        [ "${pair% *}" -eq "${pair#* }" ] 2>/dev/null || {
            [ "${pair% *}" -lt "${pair#* }" ] 2>/dev/null
            return
        }
    done
    case "$one $two" in *-*" "*-*) return 1 ;; *-*" "*) return 0 ;; *) return 1 ;; esac
}

# Sets latest, and leaves the signed list in $work/index with each JSON object on a line of its own.
newest() {
    need curl
    command -v ssh-keygen >/dev/null 2>&1 || die "needs ssh-keygen to check the release signature. Install openssh-client (Debian, Ubuntu) or openssh-clients (Fedora), then run this again."
    work=$(mktemp -d "${TMPDIR:-/tmp}/lyot.XXXXXX") || die "cannot create a temporary folder"
    printf '%s\n' "$ALLOWED_SIGNERS_CONTENT" > "$work/signers"
    fetch "releases.json 120 $SMALL" "releases.json.sig 120 $SMALL"
    verify releases.json
    tr -d ' \t\r\n' < "$work/releases.json" | tr '{}' '\n\n' > "$work/index"
    grep -Eq '"schema":1(,|$)' "$work/index" && grep -Fq '"slug":"lyot"' "$work/index" &&
        grep -Fq '"domain":"lyot.dev"' "$work/index" &&
        grep -Fq '"download_host":"get.lyot.dev"' "$work/index" || die "wrong release index"
    latest=$(sed -n 's/.*"latest":"\([^"]*\)".*/\1/p' "$work/index")
    is_tag "$latest" || die "invalid release tag"
}

# Sets version, and leaves the checked archive in $file.
download() {
    newest
    need tar
    need gzip
    case "$1" in
        latest) version=$latest ;;
        v*) version=$1 ;;
        *) version="v$1" ;;
    esac
    is_tag "$version" || die "invalid release tag"
    [ "$(grep -Fc "\"version\":\"$version\"" "$work/index")" = 1 ] ||
        die "there is no Lyot $version in the release list. Nothing changed."
    entry=$(grep -F "\"path\":\"$version/$archive\"" "$work/index" | grep -F "\"name\":\"$archive\"") ||
        die "Lyot $version has no $archive. Nothing changed."
    size=$(printf '%s\n' "$entry" | sed -n 's/.*"bytes":\([0-9]*\).*/\1/p')
    case "$size" in "" | 0* | ??????????*) die "wrong archive size in the release list" ;; esac
    [ "$size" -le 268435456 ] || die "wrong archive size in the release list"
    [ "$person" = 0 ] || printf 'Downloading Lyot %s, %d.%d MB\n' "${version#v}" "$((size / 1000000))" "$((size / 100000 % 10))"
    # The room beyond the signed size is for the lists. The size itself is checked below.
    file="$work/$archive"
    fetch "$version/SHA256SUMS 120 $SMALL" "$version/SHA256SUMS.sig 120 $SMALL" \
        "$version/$archive 1800 $((size + SMALL))"
    # Nothing looks into the archive before both signatures and its digest are checked.
    verify "$version/SHA256SUMS"
    expected=$(sed -n "s/^\([a-f0-9]\{64\}\) [ *]$(printf '%s' "$archive" | sed 's/\./\\./g')\$/\1/p" "$work/SHA256SUMS")
    [ "${#expected}" = 64 ] &&
        [ "$(printf '%s\n' "$entry" | sed -n 's/.*"sha256":"\([^"]*\)".*/\1/p')" = "$expected" ] ||
        die "signed digests disagree"
    [ "$(digest "$file")" = "$expected" ] &&
        [ "$(($(wc -c < "$file")))" = "$size" ] ||
        die "archive SHA-256 or size mismatch"
}

# Never uses archive-controlled paths, ownership or modes on disk.
unpack() {
    tar -tzf "$file" > "$work/names" 2> "$work/said" && tar -tvzf "$file" > "$work/details" 2>/dev/null ||
        die "cannot read the archive"
    # BusyBox shows a name such as ../lyot without its first part, and only says so.
    ! grep -iq "removing leading" "$work/said" || die "unsafe archive member"
    seen=" "
    while IFS= read -r member && IFS= read -r detail <&3; do
        name=${member#./}
        case "$detail" in
            d*) case "$name" in "" | .) continue ;; *) die "unsafe archive member" ;; esac ;;
            -*) ;;
            *) die "unsafe archive member" ;;
        esac
        case "$name" in
            "" | . | .. | */*) die "unsafe archive member" ;;
            lyot | lyot-server) ;;
            *) continue ;;
        esac
        case "$seen" in *" $name "*) die "duplicate or invalid binary" ;; esac
        case "$detail" in
            ???[xs]* | ??????[xs]* | ?????????[xt]*) ;;
            *) die "duplicate or invalid binary" ;;
        esac
        tar -xzOf "$file" "$member" > "$stage/$name" </dev/null || die "cannot unpack $name. Nothing changed."
        [ -s "$stage/$name" ] || die "duplicate or invalid binary"
        chmod 755 "$stage/$name"
        seen="$seen$name "
    done < "$work/names" 3< "$work/details"
    [ -e "$stage/lyot" ] && [ -e "$stage/lyot-server" ] || die "archive must contain lyot and lyot-server"
}

# Sets mode, owner and group of a file or folder, never of what a link points to.
facts() {
    line=$(ls -ldn "$1" 2>/dev/null) || line=""
    read -r mode _ owner group _ <<EOF
$line
EOF
}

# With an access list, the group bits no longer describe the group alone.
has_acl() {
    # Only these versions of ls are known to show one.
    case "$(ls --version 2>/dev/null)" in *coreutils*) ;; *) return 0 ;; esac
    line=$(ls -ld "$1") || return 0
    case "${line%% *}" in *+) return 0 ;; *) return 1 ;; esac
}

# Many distributions give each user a group of their own and umask 002, so
# mkdir -p makes ~/.local/bin group-writable without sharing it with anyone.
private_group() {
    user=$(id -un 2>/dev/null) || return 1
    [ "$(id -g "$user")" = "$1" ] && [ "$(id -gn "$user")" = "$user" ] || return 1
    line=$(getent group "$1" 2>/dev/null) || return 1
    case "${line##*:}" in "" | "$user") ;; *) return 1 ;; esac
    line=$(getent passwd) || return 1
    printf '%s\n' "$line" | while IFS=: read -r name _ _ gid _; do
        [ "$gid" != "$1" ] || [ "$name" = "$user" ] || exit 1
    done
}

safe_directory() {
    facts "$bin_dir"
    [ -d "$bin_dir" ] && [ ! -L "$bin_dir" ] && [ "$owner" = "$(id -u)" ] ||
        die "$bin_dir must be a directory you own, not a symlink"
    case "$mode" in
        ????????w*) shared=1 ;;
        ?????w*) if private_group "$group" && ! has_acl "$bin_dir"; then shared=0; else shared=1; fi ;;
        *) shared=0 ;;
    esac
    [ "$shared" = 0 ] || die "other accounts can write to $bin_dir. Run: chmod go-w $(quoted "$bin_dir")"
    # A Mac keeps access lists apart from the mode, so they can open a folder that looks private.
    # shellcheck disable=SC2010 # Only ls shows them.
    if [ "$(uname -s)" = Darwin ] && ls -lde "$bin_dir" | grep -Eq '^ *[0-9]+: .* allow .*(write|append|add_|delete|chown)'; then
        die "an access list lets other accounts write to $bin_dir. Run: chmod -N $(quoted "$bin_dir")"
    fi
    [ -w "$bin_dir" ] || die "cannot write to $bin_dir"
}

# Waits for another run in the same folder, but not for ever: whoever can read the folder can
# hold this lock. The lock ends with this process.
lock() {
    exec 9< "$bin_dir"
    if command -v flock >/dev/null 2>&1; then
        flock -w "$LOCK_WAIT" 9
    elif command -v perl >/dev/null 2>&1; then
        perl -e 'open(D, "<&=9") or exit 1; for (0 .. $ARGV[0] * 10) { exit 0 if flock(D, 6); select(undef, undef, undef, 0.1) } exit 1' "$LOCK_WAIT"
    else
        die "needs flock or perl. Install one, then run this again."
    fi || die "another installation in $bin_dir is still running, or something else holds its lock. Nothing changed. Try again later."
}

# Puts $stage/NAME in place, or only takes the old one away. Cleanup undoes every swap until the last is done.
swap() {
    case " $changed" in
        *" $1 "*) ;;
        *)
            [ ! -e "$bin_dir/$1" ] || ln "$bin_dir/$1" "$stage/old-$1" || die "cannot replace $bin_dir/$1. Nothing changed."
            changed="$1 $changed"
            ;;
    esac
    if [ -e "$stage/$1" ]; then
        mv -f "$stage/$1" "$bin_dir/$1"
    else
        rm -f "${bin_dir:?}/${1:?}"
    fi || die "cannot replace $bin_dir/$1. Nothing changed."
}

receipt() {
    printf '{"version": "%s", "hashes": {"lyot": "%s", "lyot-server": "%s"}%s}' \
        "$version" "$(digest "$stage/lyot")" "$(digest "$stage/lyot-server")" "$2" > "$stage/$1" ||
        die "cannot write to $bin_dir. Nothing changed."
}

# Installs the archive in $file, or removes Lyot.
update() {
    if [ "$1" = install ]; then
        mkdir -p "$bin_dir" || die "cannot create $bin_dir"
    elif [ ! -e "$bin_dir" ]; then
        return 0
    fi
    safe_directory
    lock
    for name in lyot lyot-server "$RECEIPT"; do
        dest="$bin_dir/$name"
        [ ! -L "$dest" ] && { [ ! -e "$dest" ] || [ -f "$dest" ]; } || die "unsafe destination $dest"
    done
    owned=""
    [ ! -e "$bin_dir/$RECEIPT" ] || owned=$(tr -d ' \t\r\n' < "$bin_dir/$RECEIPT") || die "cannot read $bin_dir/$RECEIPT"
    # An old release list can be served again long after it was signed. Only a version that
    # was asked for by name may replace a newer one.
    have=$(printf '%s\n' "$owned" | sed -n 's/.*"version":"\([^"]*\)".*/\1/p')
    if [ "$1" = install ] && [ "$requested" = latest ] && is_tag "$have" && older "$version" "$have"; then
        die "the release list names Lyot $version as the newest, but Lyot $have is installed in $bin_dir. Nothing changed. Try again later, or add --version ${version#v} to go back to that one."
    fi
    present=""
    for name in lyot lyot-server; do
        dest="$bin_dir/$name"
        [ -e "$dest" ] || continue
        sha=$(digest "$dest")
        case "$owned" in
            *"\"$name\":\"${sha:-unreadable}\""*) ;;
            *) die "refusing to replace or remove unmanaged or modified $dest" ;;
        esac
        present="$present${present:+, }\"$name\": \"$sha\""
    done
    [ -n "$present" ] || first=1
    # Left by a run that was killed. Nobody else uses them while this one has the lock.
    for name in "$bin_dir"/.lyot-stage.??????; do
        [ ! -d "$name" ] || [ -L "$name" ] || rm -rf "${name:?}"
    done
    # Only a program that is ours, as checked above. It keeps every guide if one was edited.
    if [ "$purge" = 1 ] && [ -x "$bin_dir/lyot" ]; then
        "$bin_dir/lyot" skill uninstall >/dev/null 2>&1 </dev/null || :
    fi
    stage=$(mktemp -d "$bin_dir/.lyot-stage.XXXXXX") || die "cannot write to $bin_dir"
    if [ "$1" = install ]; then
        unpack
        # Its signature was checked. Whether it runs here is known only now, and the
        # programs that work are still in place.
        "$stage/lyot" --version >/dev/null 2>&1 </dev/null ||
            die "Lyot $version does not start on this computer. Nothing changed."
        # This receipt goes first and lists the old files too, so whatever a power
        # cut leaves behind still counts as ours and can be installed over.
        receipt "$RECEIPT" ", \"replacing\": {$present}"
        receipt final ""
        swap "$RECEIPT"
    fi
    swap lyot
    swap lyot-server
    [ "$1" != install ] || mv "$stage/final" "$stage/$RECEIPT" || die "cannot write to $bin_dir. Nothing changed."
    swap "$RECEIPT"
    changed=""
}

# Whether somebody looks at a terminal that can show the card. Scripts and pipes get plain lines.
person_is_here() {
    [ "$demo" = 1 ] && [ -t 1 ] && [ -z "${CI:-}" ] && [ -z "${NO_COLOR:-}" ] || return 1
    case "${TERM:-dumb}" in dumb | linux) return 1 ;; esac
    case "$their_locale:$(uname -s)" in
        *[Uu][Tt][Ff]8* | *[Uu][Tt][Ff]-8* | :Darwin) ;;
        *) return 1 ;;
    esac
    (: < /dev/tty) 2>/dev/null
}

# Only after a first install, and only if this release has a card. Whatever happens in it, Lyot
# is installed, so its exit code does not count.
show_card() {
    [ "$person" = 1 ] && [ "$first" = 1 ] || return 0
    "$bin_dir/lyot" --help 2>/dev/null </dev/null | grep -q '^  hello ' || return 0
    # Another run need not wait until the person is done with the card.
    exec 9<&-
    rm -rf "${stage:?}" "${work:?}"
    stage="" work=""
    (
        umask "$their_umask"
        LC_ALL=$their_locale
        exec "$bin_dir/lyot" hello --installed-at "$STARTED" </dev/tty
    ) || :
    carded=1
}

next_steps() {
    found=$(command -v lyot) || found=""
    if [ -n "$found" ] && same "$found" "$bin_dir/lyot"; then
        call=lyot serve=lyot-server
    else
        call=$(quoted "$bin_dir/lyot") serve=$(quoted "$bin_dir/lyot-server")
        if [ -n "$found" ]; then
            printf 'Another lyot comes first on your PATH: %s\n' "$found"
        else
            echo "Your shell can't find lyot yet. Run this, and add it to your shell's startup file:"
        fi
        printf '  export PATH=%s:"$PATH"\n' "$(quoted "$bin_dir")"
    fi
    printf '\nOn your own:\n'
    printf '  Try your own JSON:     your-command | %s try\n' "$call"
    printf '  Teach your agents:     %s skill install\n' "$call"
    if [ "$carded" = 1 ]; then
        printf '  See the card again:    %s hello\n' "$call"
    elif [ "$demo" = 1 ]; then
        printf '  See an example:        %s demo\n' "$call"
    fi
    # An older release that somebody asked for has no server in the background.
    "$bin_dir/lyot-server" team --help 2>/dev/null </dev/null | grep -q '^  start ' || return 0
    printf '\nTo share filters with a team, on this computer or a remote server:\n'
    printf '  Add an administrator:  %s team user add <handle> --role admin\n' "$serve"
    printf '  Run in the background: %s team start    # also: status, logs, stop\n' "$serve"
    printf '  From your laptop:      ssh -N -L 17731:127.0.0.1:17731 user@server\n'
    printf '                         then open http://127.0.0.1:17731/\n'
}

# Process numbers of Lyot programs that still run from this folder.
running() {
    folder=$(cd "$bin_dir" 2>/dev/null && pwd -P) || folder=$bin_dir
    if [ -d /proc/self ]; then
        ls -l /proc/[0-9]*/exe 2>/dev/null |
            sed -n 's|.*/proc/\([0-9]*\)/exe -> \(.*\)|\1 \2|p' | sed 's/ (deleted)$//'
    else
        ps -axo pid=,comm=
    fi | while read -r pid program; do
        case "$program" in
            "$folder/lyot" | "$folder/lyot-server" | "$bin_dir/lyot" | "$bin_dir/lyot-server") echo "$pid" ;;
        esac
    done | sort -n
}

# Sets data to the folder with saved filters and history, or to nothing if there is none.
# Stops at a folder that is not safe to empty, before anything has changed.
find_data() {
    user_home=$(cd "$HOME" 2>/dev/null && pwd -P) || user_home=$HOME
    need od
    data=$(printf '%s\n' "${LYOT_HOME:-${XDG_DATA_HOME:-$HOME/.local/share}/lyot}" | tr -s /)
    case "$data/" in
        */../* | */./* | [!/]*) die "the data folder $data must be a full path without . or .. in it. Nothing changed." ;;
    esac
    # With a slash at the end, a link would look like the folder it points to.
    case "$data" in ?*/) data=${data%/} ;; esac
    # macOS keeps these behind links of its own, as src/os.rs says too.
    if [ "$(uname -s)" = Darwin ]; then
        case "$data/" in /tmp/* | /var/* | /etc/*) data="/private$data" ;; esac
    fi
    if [ ! -e "$data" ] && [ ! -L "$data" ]; then
        echo "There are no saved filters or history in $data"
        data=""
        return 0
    fi
    [ -d "$data" ] && [ ! -L "$data" ] || die "the data folder $data is a link or a file, so --purge leaves it alone. Nothing changed."
    real=$(cd "$data" 2>/dev/null && pwd -P) || die "cannot open the data folder $data. Nothing changed."
    # Lyot itself never uses a path through a link.
    [ "$real" = "$data" ] || die "the path to the data folder $data goes through a link, so --purge leaves it alone. Nothing changed."
    # Also a folder that holds the home folder, such as /home.
    case "$user_home/" in "${real%/}/"*) die "refusing to purge $data. Nothing changed." ;; esac
}

# Whether Lyot made this database. SQLite starts each one with its own name, and Lyot marks its own
# with an application_id, FK01, at byte 68.
made_by_lyot() {
    head=$(od -An -v -tx1 -N 72 "$1" 2>/dev/null | tr -d ' \t\n') || return 1
    [ "${#head}" = 144 ] || return 1
    case "$head" in 53514c69746520666f726d6174203300*464b3031) return 0 ;; *) return 1 ;; esac
}

# Removes the databases that Lyot made in folder $1, each with the files that SQLite keeps beside
# it. The person may keep other files there, databases too.
remove_databases() {
    [ -d "$1" ] && [ ! -L "$1" ] || return 0
    for item in "$1"/*.sqlite3; do
        [ -f "$item" ] && [ ! -L "$item" ] && made_by_lyot "$item" || continue
        rm -f "$item" || continue
        for beside in "$item-wal" "$item-shm" "$item-journal"; do
            [ ! -f "$beside" ] || [ -L "$beside" ] || rm -f "$beside" || :
        done
    done
}

# Removes the records and logs of team servers in the background from folder $1.
remove_runs() {
    [ -d "$1" ] && [ ! -L "$1" ] || return 0
    for item in "$1"/team-*; do
        case "$item" in *.log | *.json | *.lock | *.new | *.stop) ;; *) continue ;; esac
        [ -f "$item" ] && [ ! -L "$item" ] || continue
        rm -f "$item" || :
    done
    rmdir "$1" 2>/dev/null || :
}

# Removes the marks of the Claude Code hook from the cache folder $1, whose real path has to be $2.
remove_hints() {
    [ -d "$1/lyot" ] && [ "$(cd "$1/lyot" 2>/dev/null && pwd -P)" = "$2/lyot" ] || return 0
    hints="$2/lyot/claude-code"
    if [ -d "$hints" ] && [ ! -L "$hints" ]; then
        for hint in "$hints"/*; do
            name=${hint##*/}
            case "$name" in *[!0-9a-f]*) continue ;; esac
            [ "${#name}" = 32 ] && [ -f "$hint" ] && [ ! -L "$hint" ] || continue
            rm -f "$hint" || :
        done
        rmdir "$hints" 2>/dev/null || :
    fi
    rmdir "$2/lyot" 2>/dev/null || :
}

remove_data() {
    if [ -n "$data" ]; then
        remove_runs "$data/run"
        remove_databases "$data/teams"
        [ -L "$data/teams" ] || rmdir "$data/teams" 2>/dev/null || :
        remove_databases "$data"
        if rmdir "$data" 2>/dev/null; then
            echo "Removed saved filters and history: $data"
        else
            printf 'Files that Lyot did not make, or could not remove, are still in %s\n' "$data"
        fi
    fi
    # The Claude Code hook remembers there where it gave its hint. It uses ~/.cache. The home
    # folder itself may be behind a link, but nothing below it.
    remove_hints "$HOME/.cache" "$user_home/.cache"
    cache=$(printf '%s\n' "${XDG_CACHE_HOME:-}" | tr -s /)
    cache=${cache%/}
    case "$cache" in
        "$HOME"/*) remove_hints "$cache" "$user_home/${cache#"$HOME"/}" ;;
        /*) remove_hints "$cache" "$cache" ;;
    esac
}

# Says where the saved data is, with the same choice of folder as in src/store/files.rs.
data_stays() {
    data=${LYOT_HOME:-${FIELDKEEP_HOME:-}}
    if [ -z "$data" ]; then
        base=${XDG_DATA_HOME:-$HOME/.local/share}
        data="$base/lyot"
        [ -e "$data" ] || [ -L "$data" ] || [ ! -e "$base/fieldkeep" ] || data="$base/fieldkeep"
    fi
    if [ -e "$data" ] || [ -L "$data" ]; then
        printf 'Lyot uninstalled. Saved filters and history stay in %s\n' "$data"
    else
        printf 'Lyot uninstalled. There are no saved filters or history in %s\n' "$data"
    fi
}

# What uninstalling does not touch, but someone may expect to be gone.
left_behind() {
    pids=$(running | tr '\n' ' ')
    [ -z "$pids" ] || printf 'Lyot is still running. To stop it: kill %s\n' "${pids% }"
    guides=""
    for guide in "$HOME/.claude/skills/lyot" "$HOME/.agents/skills/lyot" "$HOME/.gemini/config/skills/lyot"; do
        [ ! -d "$guide" ] || guides="$guides $(quoted "$guide")"
    done
    [ -z "$guides" ] ||
        printf 'Agents still have the Lyot guide and will try to use it. To remove it: rm -r%s\n' "$guides"
}

main() {
    bin_dir="" requested=latest action=install demo=1 purge=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --bin-dir=* | --version=*)
                option=${1%%=*} value=${1#*=}
                shift
                set -- "$option" "$value" "$@"
                ;;
        esac
        case "$1" in
            --bin-dir | --version)
                case "${2:-}" in "" | -*) wrong "$1 needs a value" ;; esac
                if [ "$1" = --version ]; then requested=$2; else bin_dir=$2; fi
                shift
                ;;
            --print-latest) [ "$action" = uninstall ] || action=print ;;
            --no-run-demo) demo=0 ;;
            --uninstall) action=uninstall ;;
            --purge) purge=1 ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) wrong "unknown option: $1" ;;
        esac
        shift
    done
    [ "$purge" = 0 ] || [ "$action" = uninstall ] || wrong "--purge works only together with --uninstall"
    [ -n "${HOME:-}" ] || die "needs HOME. Set it to your home folder, then run this again."
    bin_dir=${bin_dir:-$HOME/.local/bin}
    case "$bin_dir" in /*) ;; *) bin_dir="$PWD/${bin_dir#./}" ;; esac
    # With a slash at the end, a link would look like the folder it points to.
    while :; do
        case "$bin_dir" in
            ?*/) bin_dir=${bin_dir%/} ;;
            ?*/.) bin_dir=${bin_dir%/.} ;;
            *) break ;;
        esac
    done
    trap cleanup EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    if [ "$action" = uninstall ]; then
        [ "$purge" = 0 ] || find_data
        update uninstall
        if [ "$purge" = 1 ]; then
            echo "Lyot uninstalled."
            remove_data
        else
            data_stays
        fi
        left_behind
        return 0
    fi
    platform
    person=0
    if [ "$action" = install ] && person_is_here; then person=1; fi
    if [ "$action" = print ]; then
        newest
        printf '%s\n' "$latest"
        return 0
    fi
    download "$requested"
    update install
    printf 'Installed verified Lyot %s in %s (lyot and lyot-server)\n' "$version" "$bin_dir"
    show_card
    next_steps
}

# Last, so that a download that was cut short does nothing.
main "$@"
