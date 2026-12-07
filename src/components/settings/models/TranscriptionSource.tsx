import React, { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  type RemoteTranscription,
  type ServerCheck,
  type ServerInfo,
} from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { Button } from "@/components/ui/Button";
import { Input } from "@/components/ui/Input";
import { SettingContainer } from "@/components/ui/SettingContainer";
import { TextDisplay } from "@/components/ui/TextDisplay";
import { ToggleSwitch } from "@/components/ui/ToggleSwitch";

const NO_REMOTE: RemoteTranscription = { enabled: false, url: "", token: "" };

const useRemote = () => {
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const remote = getSetting("remote_transcription") ?? NO_REMOTE;
  const save = useCallback(
    (next: Partial<RemoteTranscription>) => {
      const value = { ...remote, ...next };
      if (
        value.enabled !== remote.enabled ||
        value.url !== remote.url ||
        value.token !== remote.token
      ) {
        return updateSetting("remote_transcription", value);
      }
    },
    [remote, updateSetting],
  );
  return { remote, save, updating: isUpdating("remote_transcription") };
};

/** Where recordings are transcribed: here, or on another computer. */
export const SourceTabs: React.FC = () => {
  const { t } = useTranslation();
  const { remote, save, updating } = useRemote();
  const tabs = [
    { remote: false, label: t("settings.models.source.local") },
    { remote: true, label: t("settings.models.source.remote") },
  ];
  return (
    <div
      role="tablist"
      className="inline-flex gap-[3px] rounded-[9px] border border-line p-[3px]"
    >
      {tabs.map((tab) => {
        const selected = remote.enabled === tab.remote;
        return (
          <button
            key={tab.label}
            type="button"
            role="tab"
            aria-selected={selected}
            disabled={updating}
            onClick={() => save({ enabled: tab.remote })}
            className={`cursor-pointer rounded-[7px] px-[12px] py-[5px] text-sm font-medium transition-colors focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary ${selected ? "bg-logo-primary/20 text-text" : "text-ink-3 hover:text-text"}`}
          >
            {tab.label}
          </button>
        );
      })}
    </div>
  );
};

/** Lets other computers transcribe on this one's model. */
export const ServeToOthers: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();
  const enabled = getSetting("transcription_server")?.enabled ?? false;
  const [info, setInfo] = useState<ServerInfo | null>(null);
  const [updating, setUpdating] = useState(false);

  const loadInfo = useCallback(async () => {
    setInfo(await commands.getTranscriptionServerInfo());
  }, []);

  useEffect(() => {
    loadInfo();
  }, [loadInfo, enabled]);

  const toggle = async (next: boolean) => {
    setUpdating(true);
    try {
      await commands.changeTranscriptionServerSetting(next);
      await refreshSettings();
      await loadInfo();
    } finally {
      setUpdating(false);
    }
  };

  return (
    <div className="rounded-lg border border-line">
      <ToggleSwitch
        checked={enabled}
        onChange={toggle}
        isUpdating={updating}
        label={t("settings.models.serve.title")}
        description={t("settings.models.serve.description")}
        descriptionMode="tooltip"
        grouped={true}
      />
      {enabled && info && (
        <>
          {info.error ? (
            <p className="px-4 pb-2 text-sm text-error">
              {t("settings.models.serve.failed", { error: info.error })}
            </p>
          ) : (
            <TextDisplay
              label={t("settings.models.serve.address")}
              description={t("settings.models.serve.addressHelp")}
              value={`http://${info.host}:${info.port}`}
              copyable={true}
              monospace={true}
              grouped={true}
            />
          )}
          <TextDisplay
            label={t("settings.models.serve.token")}
            description={t("settings.models.serve.tokenHelp")}
            value={info.token}
            copyable={true}
            monospace={true}
            grouped={true}
          />
        </>
      )}
    </div>
  );
};

const CheckResult: React.FC<{ check: ServerCheck }> = ({ check }) => {
  const { t } = useTranslation();
  switch (check.kind) {
    case "handy":
      return (
        <span className="text-green-500">
          {check.model
            ? t("settings.models.remote.handy", { model: check.model })
            : t("settings.models.remote.handyNoModel")}
        </span>
      );
    case "t3_code":
      return (
        <span className="text-green-500">{t("settings.models.remote.t3")}</span>
      );
    case "unauthorized":
      return (
        <span className="text-error">
          {t("settings.models.remote.unauthorized")}
        </span>
      );
    case "unreachable":
      return (
        <span className="break-words text-error">
          {t("settings.models.remote.unreachable", { error: check.error })}
        </span>
      );
  }
};

/** The computer that transcribes for this one. */
export const RemoteServer: React.FC = () => {
  const { t } = useTranslation();
  const { remote, save, updating } = useRemote();
  const [url, setUrl] = useState(remote.url);
  const [token, setToken] = useState(remote.token);
  const [check, setCheck] = useState<ServerCheck | null>(null);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    setUrl(remote.url);
    setToken(remote.token);
  }, [remote.url, remote.token]);

  const saveFields = () => {
    setCheck(null);
    return save({ url: url.trim(), token: token.trim() });
  };

  const runCheck = async () => {
    setChecking(true);
    try {
      await saveFields();
      setCheck(await commands.checkRemoteTranscription(url, token));
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="flex flex-col gap-[12px]">
      <div className="rounded-lg border border-line">
        <SettingContainer
          title={t("settings.models.remote.urlLabel")}
          description={t("settings.models.remote.urlHelp")}
          grouped={true}
          layout="horizontal"
        >
          <Input
            type="url"
            value={url}
            onChange={(event) => setUrl(event.target.value)}
            onBlur={saveFields}
            placeholder={t("settings.models.remote.urlPlaceholder")}
            disabled={updating}
            spellCheck={false}
            className="w-64"
          />
        </SettingContainer>
        <SettingContainer
          title={t("settings.models.remote.tokenLabel")}
          description={t("settings.models.remote.tokenHelp")}
          grouped={true}
          layout="horizontal"
        >
          <Input
            type="password"
            value={token}
            onChange={(event) => setToken(event.target.value)}
            onBlur={saveFields}
            disabled={updating}
            autoComplete="off"
            className="w-64"
          />
        </SettingContainer>
        <div className="flex items-center gap-[12px] px-4 py-2 text-sm">
          <Button
            variant="secondary"
            size="sm"
            onClick={runCheck}
            disabled={checking || !url.trim()}
          >
            {checking
              ? t("settings.models.remote.checking")
              : t("settings.models.remote.check")}
          </Button>
          {check && <CheckResult check={check} />}
        </div>
      </div>
      <p className="px-[4px] text-sm text-ink-3">
        {t("settings.models.remote.note")}
      </p>
    </div>
  );
};
