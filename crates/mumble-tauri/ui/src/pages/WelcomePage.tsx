import { useState, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import { completeSetup } from "../preferencesStorage";
import BrandLogo from "../components/elements/BrandLogo";
import styles from "./WelcomePage.module.css";

export default function WelcomePage({ onComplete }: Readonly<{ onComplete?: () => void }>) {
  const { t } = useTranslation("server");
  const navigate = useNavigate();
  const [username, setUsername] = useState("");
  const [saving, setSaving] = useState(false);

  const handleSubmit = useCallback(
    async (e: { preventDefault: () => void }) => {
      e.preventDefault();
      if (!username.trim()) return;
      setSaving(true);
      await completeSetup("normal", username.trim());
      // Generate a default certificate for TLS client auth.
      try {
        await invoke("generate_certificate", { label: "default" });
      } catch {
        // Non-fatal - the user can still connect anonymously.
      }
      onComplete?.();
      navigate("/", { replace: true });
    },
    [username, navigate, onComplete],
  );

  return (
    <div className={styles.page}>
      <div className={styles.card}>
        {/* Logo */}
        <div className={styles.logo}>
          <BrandLogo size={52} className={styles.logoIcon} />
          <h1 className={styles.title}>{t("title")}</h1>
        </div>

        <form onSubmit={handleSubmit}>
          {/* Username */}
          <div className={styles.field}>
            <label htmlFor="welcome-username" className={styles.label}>
              {t("username")}
            </label>
            <input
              id="welcome-username"
              className={styles.input}
              type="text"
              placeholder={t("usernamePlaceholder")}
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              autoFocus
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
            />
          </div>

          <button
            className={styles.button}
            type="submit"
            disabled={!username.trim() || saving}
          >
            {saving ? t("submitting") : t("submit")}
          </button>
        </form>
      </div>
    </div>
  );
}
