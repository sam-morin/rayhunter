# Changes from wifi-station 0.10.1

Upstream: <https://github.com/BeigeBox/wifi-station>

- If the network's gateway has the same IP address as the device's own hotspot
  (often 192.168.1.1), the kernel took packets for the gateway to be for itself,
  so the two could never talk. Policy rules now send the station's traffic to
  the network first. They are only added in that case, and removed on stop.
- The DHCP hook no longer flushes an unchanged address on renewal, because that
  deletes all routes of the interface.
- The monitor restores missing routes, and reconnects if a gateway that used to
  answer pings stops doing so. Counting packets misses this, since broadcasts
  keep the counters moving.
- `prefer_2_4_ghz` joins a network on 5 GHz only if it isn't on 2.4 GHz, so that
  the hotspot can use the same channel.
