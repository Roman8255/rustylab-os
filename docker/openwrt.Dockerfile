# A real OpenWrt system (official rootfs image) with the web/ubus interface switched on.
FROM openwrt/rootfs:x86-64-23.05.5
RUN mkdir -p /var/lock /var/run && opkg update \
 && opkg install uhttpd uhttpd-mod-ubus rpcd rpcd-mod-file \
 && printf 'rustylab\nrustylab\n' | passwd root
EXPOSE 80
CMD ["/bin/sh", "-c", "mkdir -p /var/run/ubus && ubusd -s /var/run/ubus/ubus.sock & sleep 1; rpcd -s /var/run/ubus/ubus.sock & sleep 1; exec uhttpd -f -p 0.0.0.0:80 -h /www -u /ubus -U /var/run/ubus/ubus.sock"]
