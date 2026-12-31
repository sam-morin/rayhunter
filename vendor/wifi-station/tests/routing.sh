#!/bin/sh
# Tests routing against a pretend home network whose router has the same address
# as the hotspot. Needs a Linux container it may mess up:
#   docker run --rm --privileged -v <test binary>:/t:ro -v $PWD/tests:/s:ro alpine sh /s/routing.sh /t
set -e
apk add -q iproute2
ip link add lan type bridge
ip link set lan up
for n in router mac; do
    ip netns add $n
    ip link add v$n type veth peer name wlan1 netns $n
    ip link set v$n master lan up
done
ip netns add phone
ip link add bridge0 type bridge
ip link add hs0 type veth peer name eth0 netns phone
ip link set hs0 master bridge0 up
ip link set bridge0 up
ip addr add 192.168.1.1/24 dev bridge0
ip link add wlan1 type veth peer name vsta
ip link set vsta master lan up
ip link set wlan1 up
ip -n router link set wlan1 address 02:00:00:00:00:01
ip -n router addr add 192.168.1.1/24 dev wlan1
ip -n mac addr add 192.168.1.186/24 dev wlan1
ip -n phone addr add 192.168.1.50/24 dev eth0
for n in router mac; do ip -n $n link set wlan1 up; done
ip -n phone link set eth0 up
sleep 1
"$1" --ignored --nocapture shared_gateway
