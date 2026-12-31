#!/usr/bin/env bash
# Publishes a library to a stand and makes the server pick it up.
#
# The content is files and stays files (ADR 0002): publishing is a copy, and
# the only thing the server is asked to do afterwards is read the directory
# again. Nothing here writes to the library, and nothing here touches the
# database - what a reader remembers survives a republish untouched.
#
# Configuration is environment only, so the script carries no addresses of its
# own and a checkout of this repository names nobody's machine:
#
#   RHAPSOD_PUBLISH_SRC=./library
#   RHAPSOD_PUBLISH_HOST=pi
#   RHAPSOD_PUBLISH_DEST=/srv/rhapsod/content
#   RHAPSOD_PUBLISH_URL=http://pi:8084
#   RHAPSOD_PUBLISH_TOPICS=./plan.md          # optional: what could be written
#   RHAPSOD_PASSWORD='a good passphrase'      # optional: a locked stand names
#                                             # the pieces that changed only to
#                                             # its reader, and counts them for
#                                             # everybody else
#
#   ./tools/publish-content.sh
set -euo pipefail

# A `.env` next to the repository is the same file the server reads in
# development, so one place holds both halves of a local setup. Values already
# in the environment win, which is what makes a one-off publish to a different
# stand a prefix on the command line rather than an edit.
env_file="$(dirname "$0")/../.env"
if [ -f "$env_file" ]; then
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            RHAPSOD_PUBLISH_*=*|RHAPSOD_PASSWORD=*) ;;
            *) continue ;;
        esac
        name=${line%%=*}
        value=${line#*=}
        # Quotes are how a path with a space is written in a .env file; they
        # are not part of the path.
        value=${value%\"}
        value=${value#\"}
        value=${value%\'}
        value=${value#\'}
        # `-` after the name: only set what the environment has not already.
        eval "export ${name}=\"\${${name}:-\$value}\""
    done < "$env_file"
fi

: "${RHAPSOD_PUBLISH_URL:=http://localhost:8084}"

die() {
    echo "publish-content: $1" >&2
    exit 1
}

# Every requirement is checked before anything is copied: a publish that fails
# halfway across a network has already changed the stand.
[ -n "${RHAPSOD_PUBLISH_SRC:-}" ] || die "RHAPSOD_PUBLISH_SRC is not set: point it at the local library directory to publish (e.g. ./library)"
[ -n "${RHAPSOD_PUBLISH_HOST:-}" ] || die "RHAPSOD_PUBLISH_HOST is not set: name the ssh host to publish to (e.g. pi)"
[ -n "${RHAPSOD_PUBLISH_DEST:-}" ] || die "RHAPSOD_PUBLISH_DEST is not set: name the directory on the host to publish into (e.g. /srv/rhapsod/content)"
[ -d "$RHAPSOD_PUBLISH_SRC" ] || die "RHAPSOD_PUBLISH_SRC is not a directory: $RHAPSOD_PUBLISH_SRC"

# The trailing slash is what makes rsync copy the *contents* of the directory
# rather than nest it inside the destination. Getting this wrong turns
# /srv/rhapsod/content into /srv/rhapsod/content/library and indexes to zero
# pieces, so it is normalised here rather than left to whoever sets the
# variable.
src=${RHAPSOD_PUBLISH_SRC%/}
dest=${RHAPSOD_PUBLISH_DEST%/}
target="$RHAPSOD_PUBLISH_HOST:$dest"

if command -v rsync >/dev/null 2>&1; then
    # `--delete` is the point of preferring rsync: a piece removed from the
    # source has to disappear from the stand, and a copy that only ever adds
    # leaves deleted pieces on the shelf forever.
    echo "publish-content: rsync $src/ -> $target/ (with --delete)"
    rsync -a --delete "$src/" "$target/"
    copier=rsync
else
    # Windows usually has ssh and scp but no rsync. scp cannot delete, so the
    # removal is done explicitly before the copy: same end state, one more
    # round trip, and the whole directory on the wire instead of the diff.
    echo "publish-content: rsync not found, falling back to scp"
    echo "publish-content: clearing $target/ so removed pieces do not survive"
    # The contents go, the directory itself stays. Removing and recreating it
    # would give a new inode, and a container that bind-mounts this path keeps
    # the old one: the files land on the host and the server serves an empty
    # library forever. Cost the stand its first deployment.
    ssh "$RHAPSOD_PUBLISH_HOST" "mkdir -p -- '$dest' && find '$dest' -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +"
    echo "publish-content: scp $src/. -> $target/"
    scp -r "$src/." "$target/"
    copier=scp
fi

# The plan of topics, if there is one. It travels as `topics.md` beside the
# library so the reader can ask for something that has not been written yet.
#
# Copied after the library rather than with it, and this order is not
# incidental: the plan usually lives elsewhere in the author's vault, so it is
# not in the source directory, and rsync's `--delete` would remove it as a
# stray if it arrived first.
if [ -n "${RHAPSOD_PUBLISH_TOPICS:-}" ]; then
    [ -f "$RHAPSOD_PUBLISH_TOPICS" ] || die "RHAPSOD_PUBLISH_TOPICS is not a file: $RHAPSOD_PUBLISH_TOPICS"
    echo "publish-content: topics $RHAPSOD_PUBLISH_TOPICS -> $target/topics.md"
    scp "$RHAPSOD_PUBLISH_TOPICS" "$target/topics.md"
fi

# A session, when there is a password to open one with. The reindex itself asks
# for nothing - a publish must not depend on a password - but which pieces
# changed is told only to the reader, as their titles are.
url=${RHAPSOD_PUBLISH_URL%/}
jar=
cleanup() {
    if [ -n "$jar" ]; then
        # Ended with the script: left open, every publish would add a device to
        # the reader's "Signed in" list for ninety days.
        curl -fsS -X DELETE "$url/api/session" -b "$jar" >/dev/null 2>&1 || true
        rm -f "$jar"
        jar=
    fi
    return 0
}
trap cleanup EXIT
if [ -n "${RHAPSOD_PASSWORD:-}" ]; then
    jar=$(mktemp)
    # On standard input rather than on the command line, where every process on
    # the machine could read it.
    printf '{"password":"%s"}' "$(printf '%s' "$RHAPSOD_PASSWORD" | sed 's/\\/\\\\/g; s/"/\\"/g')" \
        | curl -fsS -X POST "$url/api/session" -H 'content-type: application/json' -c "$jar" --data-binary @- >/dev/null 2>&1 \
        || echo "publish-content: could not sign in to $url; what changed is counted, not named" >&2
fi

# The server holds the index in memory, so files on disk are not yet a
# library: without this the new pieces would wait for a restart. Asked for as
# text, because what comes back is for whoever is publishing to read.
echo "publish-content: reindexing $url"
if [ -n "$jar" ]; then
    receipt=$(curl -fsS -X POST "$url/api/reindex" -H 'accept: text/plain' -b "$jar")
else
    receipt=$(curl -fsS -X POST "$url/api/reindex" -H 'accept: text/plain')
fi

# How many files were sent, and how many the server ended up serving. A copy
# that lands on the host but not inside the container is invisible to every
# step above: the files are there, the reindex answers 200, and the reader
# gets an empty library. This happened on the stand's first deployment - a
# container started against a directory that was empty at the time keeps
# serving that emptiness - so the counts are compared rather than reported.
sent=$(find "$RHAPSOD_PUBLISH_SRC" -mindepth 2 -name '*.md' | wc -l | tr -d ' 
')
case "$receipt" in
    # A stand older than this script answers JSON whatever it is asked for; the
    # number of pieces is the first number in it.
    '{'*) serving=$(printf '%s' "$receipt" | tr -dc '0-9,' | cut -d, -f1) ;;
    *) serving=${receipt%% *} ;;
esac
sent=${sent:-0}
serving=${serving:-0}

echo "publish-content: published with $copier; the server now serves"
printf '%s\n' "$receipt" | sed 's/^/  /'

if [ "${serving:-0}" -eq 0 ] && [ "$sent" -gt 0 ]; then
    echo "publish-content: sent $sent pieces but the server serves none." >&2
    echo "publish-content: the files reached the host; the server is not seeing them." >&2
    echo "publish-content: restart it so it picks the directory up: docker compose restart" >&2
    exit 1
fi
