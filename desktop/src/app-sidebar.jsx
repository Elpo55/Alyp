import { useEffect, useState } from "react";
import { Activity, ArrowUpRight, Bug, FileSliders, Gamepad2, History, Monitor, PanelLeft, Settings, Trophy } from "lucide-react";
import { IconButton } from "../ui/IconButton";
import { SidebarGroup, SidebarHeader, SidebarMenu, SidebarMenuItem, sidebarMenuButtonVariants } from "../ui/Sidebar";
import { msg, t } from "./i18n";

const pages = [
  ["session", msg("Dashboard"), Monitor],
  ["profile", msg("Brawlers"), FileSliders],
  ["playstyles", msg("Playstyles"), Gamepad2],
  ["push", msg("Push all to"), Trophy],
  ["history", msg("History"), History],
  ["logs", msg("Logs"), Activity],
  ["debug", msg("Debug"), Bug],
];

export function AppSidebar({ page, navigate, toggle, showDancer, background, onError }) {
  const [release, setRelease] = useState(null);
  useEffect(() => {
    if (background) return;
    let active = true;
    async function check() {
      try {
        const tag = await window.alyp.request("checkRelease");
        if (active) setRelease(tag);
      } catch {
        return;
      }
    }
    check();
    const timer = setInterval(check, 5 * 60 * 1000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [background]);
  function link(key, label, Icon) {
    const active = page === key || (key === "settings" && page === "calibration");
    return (
      <button
        className={sidebarMenuButtonVariants()}
        data-slot="sidebar-menu-button"
        data-active={active}
        aria-keyshortcuts={key === "settings" ? "Control+, Meta+," : undefined}
        aria-current={active ? (page === key ? "page" : "location") : undefined}
        onClick={() => navigate(key)}
      >
        <Icon aria-hidden="true" />
        <span>{t(label)}</span>
      </button>
    );
  }
  return (
    <aside id="app-sidebar" data-app-sidebar>
      <SidebarHeader>
        <div className="brandbar">
          <IconButton icon={PanelLeft} label={t("Hide sidebar")} {...toggle} />
          <img src="brand.png" alt="" width="23" height="23" />
          <b>Alyp</b>
        </div>
      </SidebarHeader>
      <SidebarGroup aria-label={t("Workspace")}>
        <SidebarMenu>
          {pages.map(([key, label, Icon]) => (
            <SidebarMenuItem key={key}>{link(key, label, Icon)}</SidebarMenuItem>
          ))}
        </SidebarMenu>
      </SidebarGroup>
      <div className="sidebar-art" aria-hidden="true">
        {showDancer && <img src="shigure-ui-dance.gif" alt="" width="200" height="155" draggable={false} />}
      </div>
      <div className="sidebar-settings">
        {link("settings", msg("Settings"), Settings)}
        {release && (
          <button type="button" className="release-notice"
            title={t("Open Alyp {version} on GitHub", { version: release })}
            aria-label={t("Update available: open Alyp {version} on GitHub", { version: release })}
            onClick={() => window.alyp.request("openRelease").catch(onError)}>
            {t("Update")} <ArrowUpRight size={13} aria-hidden="true" />
          </button>
        )}
      </div>
    </aside>
  );
}
