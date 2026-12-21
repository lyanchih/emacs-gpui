# One POSIX shell per host. CPU percentages use consecutive /proc/stat samples.
export LC_ALL=C
prev=0
idle=0
last_net=
while :; do
    read -r _ u n s i w irq soft steal rest < /proc/stat || exit 1
    total=$((u+n+s+i+w+irq+soft+steal))
    if [ "$prev" -gt 0 ] && [ "$total" -gt "$prev" ]; then
        echo "CPU $((100-100*(i+w-idle)/(total-prev)))"
    fi
    prev=$total
    idle=$((i+w))
    awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} END {if(t) printf "RAM %.0f  %.0f / %.0f MiB\n",100*(t-a)/t,(t-a)/1024,t/1024}' /proc/meminfo
    awk '{print "Load average    "$1"    "$2"    "$3}' /proc/loadavg
    net=$(awk 'FILENAME=="/proc/uptime"{time=$1;next} $1 ~ /:$/ && $1!="lo:"{rx+=$2;tx+=$10}
        END {printf "%.2f %.0f %.0f",time,rx,tx}' /proc/uptime /proc/net/dev)
    if [ -n "$last_net" ]; then
        echo "$last_net $net" | awk '$4>$1 && $5>=$2 && $6>=$3 {
            printf "Network    RX %.1f KiB/s    TX %.1f KiB/s\n",($5-$2)/1024/($4-$1),($6-$3)/1024/($4-$1)}'
    fi
    last_net=$net
    if command -v tegrastats >/dev/null && command -v timeout >/dev/null; then
        timeout 2 tegrastats --interval 500 | head -n 1
    elif command -v nvidia-smi >/dev/null; then
        nvidia-smi --query-gpu=index,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw --format=csv,noheader,nounits |
            awk -F ', ' '{print "GPU"$1" "$2"  "$3"/"$4" MiB    "$5" C    "$6" W"}'
    else
        echo "GPU telemetry unavailable"
    fi
    echo "PID CPU% MEM% PROCESS"
    ps -eo pid,pcpu,pmem,comm --no-headers --sort=-pcpu | head -n 12
    echo __sample__ || exit
    sleep 1
done
