# Runs on the TV as root while `checks` runs, and does the tasks that the log of the app asks for:
#   key <code>  presses a key of the remote
#   hold        stops the CEC service, which moves the sound away from a receiver that does not answer
#   receiver <codec> <atmos>  writes what the CEC service writes after the answer of a receiver: 1 PCM, 2 AC-3, 3 E-AC-3,
#               and 1 for a receiver with Atmos.
#               Then it writes ready into the file digital-output
#   free        starts the CEC service again and restores the codec and Atmos
#   output      writes into the same file the formats of the digital output since the last hold, from the kernel log,
#               and legacy 0 if the encoder of the TV can send Atmos in E-AC-3
#   restart     writes into the same file if the sound DSP restarted after the last hold: yes or no
data=${1:-/home/owner/apps_rw/org.example.checks/data}
seconds=${2:-120}
log=$data/org.example.checks.log
cec=$(pidof hdmicec-service)
codec=memory/cec-service/receiver_cec_codec_support
atmos=memory/cec-service/receiver_atmos_support
value() { vconftool get $1 | sed -n 's/.*value = \([0-9]*\).*/\1/p'; }
earlier=$(value $codec)
earlier_atmos=$(value $atmos)
set_key() { [ -z "$2" ] || vconftool set -f -t int "$1" "$2"; }
free() { set_key $codec "$earlier"; set_key $atmos "$earlier_atmos"; kill -CONT "$cec" 2>/dev/null; held=0; }
byte() { printf '\\%03o' "$1"; }
event() { printf "\\0\\0\\0\\0\\0\\0\\0\\0$(byte "$1")\\0$(byte $(($2 % 256)))$(byte $(($2 / 256)))$(byte "$3")\\0\\0\\0"; }
now() { cut -d. -f1 /proc/uptime; }
# The time of the last kernel message. /proc/uptime also counts the standby time, so it is ahead of the kernel log.
last() { dmesg | tail -1 | sed 's/^\[ *\([0-9.]*\)\].*/\1/'; }
trap free EXIT
trap 'exit 1' HUP INT TERM
done=0
held=0
start=$(now)
since=$(last)
while [ $(($(now) - start)) -lt "$seconds" ]; do
  task=$(grep -a 'checks: helper: ' "$log" 2>/dev/null | sed -n "$((done + 1))s/.*helper: //p")
  # The deadlock watchdog of the TV ends a service that stands still for a long time.
  if [ "$held" != 0 ] && [ $(($(now) - held)) -ge 6 ]; then
    free; echo 'free after the limit'
  fi
  if [ -z "$task" ]; then sleep 0.1; continue; fi
  done=$((done + 1))
  echo "$task"
  case $task in
    key*)
      code=${task#key }
      { event 1 "$code" 1; event 0 0 0; } > /dev/input/event1
      { event 1 "$code" 0; event 0 0 0; } > /dev/input/event1 ;;
    hold) kill -STOP "$cec"; held=$(now); since=$(last) ;;
    receiver*) task=${task#receiver }; set_key $atmos "${task#* }"; set_key $codec "${task% *}"; echo ready > "$data/digital-output" ;;
    free) free ;;
    output)
      dmesg | sed -n 's/^\[ *\([0-9.]*\)\].*legacy ddplus out: put \([01]\).*/\1 legacy \2/p
        s/^\[ *\([0-9.]*\)\].*\] ARC OUT Format\[ *\([^]]*[^] ]\) *\].*Device\[\([^]]*\)\].*/\1 \2 on \3/p' |
        awk -v since="$since" '$2 == "legacy" { legacy = $3; next } { time = $1; sub(/^[^ ]* /, ""); last = $0 } time + 0 > since + 0 { all = all (all ? "; " : "") $0 }
          END { print (all ? all : last) ", legacy " legacy }' > "$data/digital-output" ;;
    restart)
      dmesg | awk -F'[][]' -v since="$since" '/Malloc Fail! Reboot|call lldAeReboot/ && $2 + 0 > since + 0 { found = 1 }
        END { print found ? "yes" : "no" }' > "$data/digital-output" ;;
  esac
done
