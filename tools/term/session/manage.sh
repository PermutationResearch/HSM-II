#!/bin/sh
set -eu
chat="$(dirname "$0")/Open Blood.command"
while :; do
    printf '\nBlood sessions\n'
    "$chat" status || true
    printf '\n1  Open or restore Blood\n2  New agent tab\n3  Reopen closed tab\n4  List sessions\n5  Detach desktop and keep running\n6  Pair phone\n7  List devices\n8  Revoke device\n9  Resume last saved chat in a new tab\nQ  Exit\n> '
    read -r choice || exit 0
    case $choice in
        1) "$chat" open || true ;;
        2) "$chat" new || true ;;
        3) "$chat" reopen || true ;;
        4) "$chat" sessions || true ;;
        5) "$chat" detach || true ;;
        6)
            printf 'Only on a trusted network. A paired device can view and control all these sessions.\nEnter the LAN address of this Mac and port (e.g. 192.168.1.12:8477), or leave blank to cancel.\n> '
            read -r host || exit 0
            [ -n "$host" ] || continue
            printf 'Scan the single-use code in Blood on your phone. Keep this window open. Ctrl+C stops sharing.\n'
            exec "$chat" pair "$host"
            ;;
        7) "$chat" devices || true ;;
        8) printf 'Device ID to revoke > '; read -r id || exit 0; "$chat" revoke "$id" || true ;;
        9) "$chat" resume || true ;;
        q|Q) exit 0 ;;
    esac
done
