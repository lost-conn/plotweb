#!/usr/bin/env bash
# Seeds a scratch PlotWeb server (localhost:3000) with demo data for design capture.
set -euo pipefail
cd "$(dirname "$0")"
B=http://127.0.0.1:3000/api
J=cookies.txt
USER_NAME=designer
USER_PASS=$(cat pass.txt 2>/dev/null || (openssl rand -hex 12 | tee pass.txt))
rm -f $J
c() { curl -sS -b $J -c $J -H 'Content-Type: application/json' "$@"; }

c -X POST $B/auth/register -d "{\"username\":\"$USER_NAME\",\"email\":\"designer@example.test\",\"password\":\"$USER_PASS\"}" >/dev/null || true
c -X POST $B/auth/login -d "{\"username\":\"$USER_NAME\",\"password\":\"$USER_PASS\",\"remember_me\":true}"; echo

mk_book() { c -X POST $B/books -d "{\"title\":\"$1\",\"description\":\"$2\"}" | python3 -c 'import sys,json;print(json.load(sys.stdin)["id"])'; }
BOOK=$(mk_book "The Frozen Canal" "A clerk in a canal city finds her own debts written under the ice.")
mk_book "Salt Roads" "Caravan-mapmakers chase a coastline that moves." >/dev/null
mk_book "Untitled Novella" "" >/dev/null
echo "BOOK=$BOOK" > ids.env

curl -sS -b $J -X POST -F "file=@manuscript.md" $B/books/$BOOK/import/confirm | head -c 300; echo

note() { c -X POST $B/books/$BOOK/notes -d "{\"title\":\"$1\",\"parent_id\":$2,\"color\":$3}" | python3 -c 'import sys,json;print(json.load(sys.stdin)["id"])'; }
CHARS=$(note "Characters" null null)
note "Mira Okonjo" "\"$CHARS\"" '"teal"' >/dev/null
note "The Lamplighter" "\"$CHARS\"" '"violet"' >/dev/null
note "Old Tobiah" "\"$CHARS\"" null >/dev/null
PLACES=$(note "Places" null null)
note "Vell" "\"$PLACES\"" '"amber"' >/dev/null
note "Sallow Bridge" "\"$PLACES\"" null >/dev/null
note "The House of Red Wax" null '"red"' >/dev/null

CHS=$(c $B/books/$BOOK/chapters)
CH1=$(echo "$CHS" | python3 -c 'import sys,json;print(json.load(sys.stdin)[0]["id"])')
echo "CH1=$CH1" >> ids.env

LINK=$(c -X POST $B/books/$BOOK/beta-links -d '{"reader_name":"Ada","max_chapter_index":null}')
echo "$LINK" | head -c 300; echo
TOKEN=$(echo "$LINK" | python3 -c 'import sys,json;d=json.load(sys.stdin);print(d.get("token") or d["link"]["token"])')
echo "TOKEN=$TOKEN" >> ids.env
curl -sS -H 'Content-Type: application/json' -X POST $B/beta/$TOKEN/feedback -d "{\"chapter_id\":\"$CH1\",\"selected_text\":\"thin as paper, grey as old pewter\",\"context_block\":\"\",\"comment\":\"Love this image. Is the pewter a hint about the lamplighter's trade?\"}" | head -c 200; echo
curl -sS -H 'Content-Type: application/json' -X POST $B/beta/$TOKEN/feedback -d "{\"chapter_id\":\"$CH1\",\"selected_text\":\"something knocked three times against the stone\",\"context_block\":\"\",\"comment\":\"Chills. Great last line.\"}" | head -c 200; echo
cat ids.env
