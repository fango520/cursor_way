import { useEffect, useMemo, useRef, useState } from "react";
import type { Model } from "../../shared/api";
import { api } from "../../shared/api";
import { ModelSelect, type ModelSelectOption } from "../../shared/ui/ModelSelect";
import { modelGroupDisplayName } from "../../shared/utils/modelProvider";
import { Button } from "../../shared/ui/Button";
import { useMessage } from "../../shared/ui/message";
import { CursorModelTestResult, type CursorModelTestState } from "./CursorModelTestResult";
import styles from "./CursorModelTestPanel.module.scss";

type ActiveTest = {
  modelHash: string;
  testId: string;
  controller: AbortController;
};

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

/** Read-only model connectivity tests used by the legacy home settings dialog. */
export function CursorModelTestPanel({ models }: { models: Model[] }) {
  const message = useMessage();
  const [selectedHash, setSelectedHash] = useState("");
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<CursorModelTestState | undefined>();
  const activeTest = useRef<ActiveTest | null>(null);
  const options = useMemo<ModelSelectOption[]>(() => models.map((model) => ({
    value: model.model_hash,
    label: model.display_name || model.model_id,
    group: modelGroupDisplayName(model.group_name) ?? (model.type === "anthropic" ? "Anthropic" : "OpenAI"),
  })), [models]);
  const selectedModel = models.find((model) => model.model_hash === selectedHash) ?? null;

  useEffect(() => {
    setSelectedHash((current) => models.some((model) => model.model_hash === current)
      ? current
      : models[0]?.model_hash ?? "");
  }, [models]);

  useEffect(() => {
    setResult(undefined);
  }, [selectedHash]);

  useEffect(() => () => {
    const active = activeTest.current;
    if (!active) return;
    active.controller.abort();
    void api.cancelModelTest(active.modelHash, active.testId).catch(() => undefined);
  }, []);

  const cancelModelTest = async () => {
    const active = activeTest.current;
    if (!active) return;
    active.controller.abort();
    try {
      await api.cancelModelTest(active.modelHash, active.testId);
    } catch (cause) {
      message(t("取消测试失败：{error}", { error: errorText(cause) }), { duration: 5_000 });
    }
  };

  const testSelectedModel = async () => {
    if (!selectedModel) return;
    if (activeTest.current) {
      await cancelModelTest();
      return;
    }
    const active: ActiveTest = {
      modelHash: selectedModel.model_hash,
      testId: crypto.randomUUID(),
      controller: new AbortController(),
    };
    activeTest.current = active;
    setTesting(true);
    setResult(undefined);
    try {
      const next = await api.testModel(selectedModel.model_hash, active.testId, active.controller.signal);
      setResult({ status: "success", result: next });
      message(t("模型 {model} 连通性测试成功（{duration} ms）", {
        model: selectedModel.display_name,
        duration: next.duration_ms,
      }));
    } catch (cause) {
      if (active.controller.signal.aborted) {
        setResult({ status: "cancelled" });
        return;
      }
      const error = errorText(cause);
      setResult({ status: "error", error });
      message(t("连通性测试失败：{error}", { error }), { duration: 5_000 });
    } finally {
      if (activeTest.current === active) activeTest.current = null;
      setTesting(false);
    }
  };

  const statusText = testing
    ? t("正在测试...")
    : result?.status === "success"
    ? t("测试完成")
    : result?.status === "error"
    ? t("测试失败")
    : selectedModel
    ? t("请选择模型后发送测试")
    : t("暂无已加载模型");

  return <div className={styles.panel}>
    {!models.length ? (
      <div className={styles.empty}>{t("暂无已加载模型")}</div>
    ) : (
      <>
        <div className={styles.selector}>
          <label className={styles.label}>{t("选择模型")}</label>
          <ModelSelect
            label={t("选择模型")}
            options={options}
            mode="single"
            value={selectedHash}
            disabled={testing}
            onChange={setSelectedHash}
          />
        </div>
        <div className={styles.selectedModel}>
          <span>{selectedModel?.display_name || t("请选择模型")}</span>
          {selectedModel && <small>{selectedModel.model_id}</small>}
        </div>
        <div className={styles.statusLine}>{statusText}</div>
        <div className={styles.result}>
          <CursorModelTestResult state={result} testing={testing} />
        </div>
        <div className={styles.actions}>
          <Button size="small" disabled={!selectedModel} onClick={() => void testSelectedModel()}>
            {testing ? t("取消测试") : t("发送测试")}
          </Button>
        </div>
      </>
    )}
  </div>;
}
