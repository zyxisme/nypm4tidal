include $(TOPDIR)/rules.mk

PKG_NAME:=luci-app-nypm4tidal
PKG_VERSION:=0.2.15
PKG_RELEASE:=1
PKG_LICENSE:=MIT
PKG_BUILD_DEPENDS:=rust/host
PKG_BUILD_PARALLEL:=1

include $(INCLUDE_DIR)/package.mk
include $(TOPDIR)/feeds/packages/lang/rust/rust-package.mk

define Package/luci-app-nypm4tidal
  SECTION:=luci
  CATEGORY:=LuCI
  SUBMENU:=3. Applications
  TITLE:=nypm4tidal Bluetooth playback proxy
  DEPENDS:=@AUDIO_SUPPORT +luci-base +rpcd +mpd-full +pulseaudio-daemon-avahi +bluez-daemon +kmod-bluetooth
endef

define Package/luci-app-nypm4tidal/description
 Rust playback control daemon and LuCI page for a TIDAL server-backed MPD target.
endef

define Package/luci-app-nypm4tidal/conffiles
/etc/config/nypm4tidal
endef

define Build/Prepare
	$(INSTALL_DIR) $(PKG_BUILD_DIR)
	$(CP) ./proxy/Cargo.toml ./proxy/Cargo.lock ./proxy/src $(PKG_BUILD_DIR)/
endef

define Package/luci-app-nypm4tidal/install
	$(INSTALL_DIR) $(1)/usr/bin
	$(INSTALL_BIN) $(PKG_INSTALL_DIR)/bin/nypm4tidal-luci-proxy $(1)/usr/bin/
	$(INSTALL_DIR) $(1)/etc/config
	$(INSTALL_CONF) ./root/etc/config/nypm4tidal $(1)/etc/config/
	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./root/etc/init.d/nypm4tidal $(1)/etc/init.d/
	$(INSTALL_DIR) $(1)/usr/share/rpcd/acl.d
	$(INSTALL_DATA) ./root/usr/share/rpcd/acl.d/luci-app-nypm4tidal.json $(1)/usr/share/rpcd/acl.d/
	$(INSTALL_DIR) $(1)/usr/share/luci/menu.d
	$(INSTALL_DATA) ./root/usr/share/luci/menu.d/luci-app-nypm4tidal.json $(1)/usr/share/luci/menu.d/
	$(INSTALL_DIR) $(1)/www/luci-static/resources/view/nypm4tidal
	$(INSTALL_DATA) ./htdocs/luci-static/resources/view/nypm4tidal/player.js $(1)/www/luci-static/resources/view/nypm4tidal/
endef

$(eval $(call BuildPackage,luci-app-nypm4tidal))
