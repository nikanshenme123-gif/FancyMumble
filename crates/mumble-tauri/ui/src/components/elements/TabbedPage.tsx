import { ChevronLeftIcon, ChevronRightIcon } from "../../icons";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { isMobile } from "../../utils/platform";
import { pushMobileBackHandler } from "../../utils/mobileBack";
import styles from "./TabbedPage.module.css";

export interface TabDef<T extends string> {
  id: T;
  label: string;
  icon: ReactNode;
}

interface TabbedPageProps<T extends string> {
  heading: string;
  tabs: readonly TabDef<T>[];
  activeTab: T;
  onTabChange: (tab: T) => void;
  onBack: () => void;
  /** Incrementing signal to jump directly into the detail view on mobile (e.g. search selection). */
  mobileDetailSignal?: number;
  /** Extra CSS class applied to `.mainArea` (e.g. grid layout for preview pane). */
  mainAreaClassName?: string;
  /** Optional content rendered in the sidebar between the heading and the tab
   *  list (e.g. a settings search box). */
  sidebarExtra?: ReactNode;
  children: ReactNode;
}

const BackIcon = <ChevronLeftIcon width={18} height={18} />;

function useCompactViewport(): boolean {
  const [compact, setCompact] = useState(() => {
    if (isMobile) return true;
    if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
      return window.matchMedia("(max-width: 768px)").matches;
    }
    return false;
  });

  useEffect(() => {
    if (isMobile) {
      setCompact(true);
      return;
    }
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const mql = window.matchMedia("(max-width: 768px)");
    const handler = (e: MediaQueryListEvent) => setCompact(e.matches);
    mql.addEventListener("change", handler);
    return () => mql.removeEventListener("change", handler);
  }, []);

  return compact;
}

export function TabbedPage<T extends string>({
  heading,
  tabs,
  activeTab,
  onTabChange,
  onBack,
  mobileDetailSignal,
  mainAreaClassName,
  sidebarExtra,
  children,
}: Readonly<TabbedPageProps<T>>) {
  const { t } = useTranslation("common");
  const isCompact = useCompactViewport();
  const [mobileDetailOpen, setMobileDetailOpen] = useState(false);

  useEffect(() => {
    if (mobileDetailSignal && mobileDetailSignal > 0 && isCompact) {
      setMobileDetailOpen(true);
    }
  }, [mobileDetailSignal, isCompact]);

  useEffect(() => {
    if (!isCompact || !mobileDetailOpen) return;
    return pushMobileBackHandler(() => {
      setMobileDetailOpen(false);
      return true;
    });
  }, [isCompact, mobileDetailOpen]);

  const activeTabDef = tabs.find((item) => item.id === activeTab);

  const mainCls = [
    styles.mainArea,
    mainAreaClassName ?? "",
    isCompact && !mobileDetailOpen ? styles.mobileHidden : "",
  ].filter(Boolean).join(" ");

  const sidebarCls = [
    styles.sidebar,
    isCompact && mobileDetailOpen ? styles.mobileHidden : "",
  ].filter(Boolean).join(" ");

  return (
    <div className={styles.page}>
      <nav className={sidebarCls}>
        <button
          className={styles.backBtn}
          onClick={onBack}
          aria-label={t("tabbedPage.backAriaLabel")}
        >
          {BackIcon}
          <span>{t("tabbedPage.back")}</span>
        </button>

        <h2 className={styles.sidebarHeading}>{heading}</h2>

        {sidebarExtra}

        <ul className={styles.tabList}>
          {tabs.map((tabItem) => (
            <li key={tabItem.id}>
              <button
                className={`${styles.tabBtn} ${activeTab === tabItem.id ? styles.tabBtnActive : ""}`}
                onClick={() => {
                  onTabChange(tabItem.id);
                  if (isCompact) setMobileDetailOpen(true);
                }}
              >
                <span className={styles.tabIcon}>{tabItem.icon}</span>
                <span className={styles.tabLabel}>{tabItem.label}</span>
                {isCompact && (
                  <ChevronRightIcon className={styles.tabChevron} width={16} height={16} />
                )}
              </button>
            </li>
          ))}
        </ul>
      </nav>

      <div className={mainCls}>
        {isCompact && mobileDetailOpen && (
          <div className={styles.mobileDetailBar}>
            <button
              type="button"
              className={styles.mobileDetailBackBtn}
              onClick={() => setMobileDetailOpen(false)}
              aria-label={t("tabbedPage.backAriaLabel")}
            >
              {BackIcon}
            </button>
            <span className={styles.mobileDetailTitle}>
              {activeTabDef?.label ?? heading}
            </span>
          </div>
        )}
        {children}
      </div>
    </div>
  );
}
