import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { RemoteTranscription as RemoteTranscriptionValue } from "@/bindings";
import { useSettings } from "../../hooks/useSettings";
import { Input } from "../ui/Input";
import { SettingContainer } from "../ui/SettingContainer";
import { ToggleSwitch } from "../ui/ToggleSwitch";

interface RemoteTranscriptionProps {
  descriptionMode?: "tooltip" | "inline";
  grouped?: boolean;
}

const DISABLED: RemoteTranscriptionValue = {
  enabled: false,
  url: "",
  token: "",
};

export const RemoteTranscription: React.FC<RemoteTranscriptionProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const saved = getSetting("remote_transcription") ?? DISABLED;
  const [url, setUrl] = useState(saved.url);
  const [token, setToken] = useState(saved.token);
  const updating = isUpdating("remote_transcription");

  useEffect(() => {
    setUrl(saved.url);
    setToken(saved.token);
  }, [saved.url, saved.token]);

  const save = (next: Partial<RemoteTranscriptionValue>) => {
    const value = { ...saved, url: url.trim(), token: token.trim(), ...next };
    if (
      value.enabled !== saved.enabled ||
      value.url !== saved.url ||
      value.token !== saved.token
    ) {
      updateSetting("remote_transcription", value);
    }
  };

  return (
    <>
      <ToggleSwitch
        checked={saved.enabled}
        onChange={(enabled) => save({ enabled })}
        isUpdating={updating}
        label={t("settings.advanced.remoteTranscription.title")}
        description={t("settings.advanced.remoteTranscription.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
      {saved.enabled && (
        <>
          <SettingContainer
            title={t("settings.advanced.remoteTranscription.urlLabel")}
            description={t("settings.advanced.remoteTranscription.urlHelp")}
            descriptionMode={descriptionMode}
            grouped={grouped}
            layout="horizontal"
          >
            <Input
              type="url"
              value={url}
              onChange={(event) => setUrl(event.target.value)}
              onBlur={() => save({})}
              placeholder={t(
                "settings.advanced.remoteTranscription.urlPlaceholder",
              )}
              disabled={updating}
              spellCheck={false}
              className="w-64"
            />
          </SettingContainer>
          <SettingContainer
            title={t("settings.advanced.remoteTranscription.tokenLabel")}
            description={t("settings.advanced.remoteTranscription.tokenHelp")}
            descriptionMode={descriptionMode}
            grouped={grouped}
            layout="horizontal"
          >
            <Input
              type="password"
              value={token}
              onChange={(event) => setToken(event.target.value)}
              onBlur={() => save({})}
              disabled={updating}
              autoComplete="off"
              className="w-64"
            />
          </SettingContainer>
        </>
      )}
    </>
  );
};
