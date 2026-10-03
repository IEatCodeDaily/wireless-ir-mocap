"use client";

import { useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Cable,
  CheckCircle2,
  CircleAlert,
  HardDriveUpload,
  LoaderCircle,
  Radio,
  ShieldCheck,
} from "lucide-react";

import { api, type NodeState } from "@/lib/api";
import { useStore } from "@/lib/store";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { PageHeader } from "@/components/page-header";

type FlashState = { kind: "working" | "success" | "error"; message: string };

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function nodeLabel(node: NodeState) {
  return `Node ${node.node_id ?? "?"}`;
}

type NodeHealth = { build_id?: string; version?: string; built?: string; partition?: string; sensor_pid?: number; frex?: boolean };

const SENSOR_NAMES: Record<number, string> = { 0x5640: "OV5640", 0x3660: "OV3660", 0x2640: "OV2640" };

/* No sensor_pid = firmware older than sensor reporting; 0 = not probed yet. */
function sensorLabel(h: NodeHealth): string {
  if (h.sensor_pid === undefined) return "—";
  if (h.sensor_pid === 0) return "not probed";
  return SENSOR_NAMES[h.sensor_pid] ?? `0x${h.sensor_pid.toString(16)}`;
}

/* The running image, read from the node itself (GET :8082/health). Firmware
 * before the version field still reports build_id, the ELF hash prefix. */
function RunningFirmware({ ip }: { ip: string }) {
  const { data, isError } = useQuery({
    queryKey: ["node-health", ip],
    queryFn: async () => {
      const response = await fetch(`http://${ip}:8082/health`, { cache: "no-store" });
      if (!response.ok) throw new Error(`health ${response.status}`);
      return (await response.json()) as NodeHealth;
    },
    refetchInterval: 10_000,
  });
  if (isError) return <p className="mb-3 text-xs text-muted-foreground">Firmware: unreachable</p>;
  return (
    <dl className="mb-3 grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 text-xs">
      <dt className="text-muted-foreground">Version</dt>
      <dd className="truncate font-mono">{data ? data.version ?? "—" : "…"}</dd>
      <dt className="text-muted-foreground">Build</dt>
      <dd className="truncate font-mono">{data ? data.build_id ?? "—" : "…"}</dd>
      <dt className="text-muted-foreground">Built</dt>
      <dd className="truncate font-mono">{data ? data.built ?? "—" : "…"}</dd>
      <dt className="text-muted-foreground">Slot</dt>
      <dd className="truncate font-mono">{data ? data.partition ?? "—" : "…"}</dd>
      <dt className="text-muted-foreground">Sensor</dt>
      <dd className="flex items-center gap-1.5 truncate font-mono">
        {data ? sensorLabel(data) : "…"}
        {data?.frex === false && data.sensor_pid ? (
          <Badge variant="outline" className="border-amber-500/40 px-1 py-0 text-[10px] text-amber-300">
            no FREX sync
          </Badge>
        ) : null}
      </dd>
    </dl>
  );
}

function Result({ state }: { state?: FlashState }) {
  if (!state) return null;
  const Icon = state.kind === "working" ? LoaderCircle : state.kind === "success" ? CheckCircle2 : CircleAlert;
  return (
    <div
      className={`mt-3 flex items-start gap-2 rounded-md border p-3 text-xs ${
        state.kind === "success"
          ? "border-green-500/30 bg-green-500/10 text-green-300"
          : state.kind === "error"
            ? "border-red-500/30 bg-red-500/10 text-red-300"
            : "border-primary/30 bg-primary/10 text-primary"
      }`}
    >
      <Icon className={`mt-0.5 size-4 shrink-0 ${state.kind === "working" ? "animate-spin" : ""}`} />
      <span className="whitespace-pre-wrap">{state.message}</span>
    </div>
  );
}

export default function FirmwarePage() {
  const nodes = useStore((state) => state.nodes);
  const [firmware, setFirmware] = useState<File | null>(null);
  const [token, setToken] = useState("");
  const [results, setResults] = useState<Record<string, FlashState>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const queryClient = useQueryClient();

  const wifiNodes = useMemo(
    () => nodes.filter((node) => node.online && node.ip_address && node.firmware_protocol === 1),
    [nodes],
  );
  const uartNodes = useMemo(
    () => nodes.filter((node) => node.online && /^COM\d+$/i.test(node.port) && node.connection !== "wifi"),
    [nodes],
  );

  function selectFirmware(file: File | null) {
    setResults({});
    if (file && !file.name.toLowerCase().endsWith(".bin")) {
      setFirmware(null);
      setResults({ file: { kind: "error", message: "Select an ESP-IDF application .bin file." } });
      return;
    }
    setFirmware(file);
  }

  async function ota(node: NodeState) {
    if (!firmware || !node.ip_address) return;
    const key = `ota-${node.port}`;
    setBusy(key);
    setResults((old) => ({
      ...old,
      [key]: { kind: "working", message: "Uploading, rebooting, and waiting through rollback confirmation…" },
    }));
    try {
      const message = await api.otaFirmware(node.ip_address, firmware, token, node.node_id);
      setResults((old) => ({ ...old, [key]: { kind: "success", message } }));
    } catch (error) {
      setResults((old) => ({ ...old, [key]: { kind: "error", message: errorMessage(error) } }));
    } finally {
      setBusy(null);
      void queryClient.invalidateQueries({ queryKey: ["node-health", node.ip_address] });
    }
  }

  async function uart(node: NodeState) {
    if (!firmware) return;
    const key = `uart-${node.port}`;
    setBusy(key);
    setResults((old) => ({
      ...old,
      [key]: { kind: "working", message: "Entering ROM bootloader, writing four verified images, and restarting…" },
    }));
    try {
      const message = await api.uartFlashFirmware(node.port, firmware);
      setResults((old) => ({ ...old, [key]: { kind: "success", message } }));
    } catch (error) {
      setResults((old) => ({ ...old, [key]: { kind: "error", message: errorMessage(error) } }));
    } finally {
      setBusy(null);
    }
  }

  async function updateAll(mode: "ota" | "uart") {
    const targets = mode === "ota" ? wifiNodes : uartNodes;
    for (const node of targets) {
      if (mode === "ota") await ota(node);
      else await uart(node);
    }
  }

  const canStart = firmware !== null && busy === null;

  return (
    <div className="mx-auto max-w-5xl space-y-6">
      <PageHeader title="Firmware Update" description="Deploy one ESP32-S3 application image over Wi-Fi OTA or recover/bootstrap a node over UART." />

      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2"><HardDriveUpload className="size-4" /> Application image</CardTitle>
          <CardDescription>The same validated .bin can be used by either update method.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <Input
            type="file"
            accept=".bin,application/octet-stream"
            onChange={(event) => selectFirmware(event.target.files?.[0] ?? null)}
          />
          {firmware && (
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <ShieldCheck className="size-4 text-green-400" />
              <span className="font-mono">{firmware.name}</span>
              <span>({(firmware.size / 1024).toFixed(1)} KiB)</span>
            </div>
          )}
          <Result state={results.file} />
        </CardContent>
      </Card>

      <Tabs defaultValue="ota">
        <TabsList>
          <TabsTrigger value="ota"><Radio /> Wi-Fi OTA</TabsTrigger>
          <TabsTrigger value="uart"><Cable /> UART bootstrap</TabsTrigger>
        </TabsList>

        <TabsContent value="ota" className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>Authenticated OTA</CardTitle>
              <CardDescription>
                Nodes update one at a time. Success requires the expected node ID to return and remain healthy past the rollback window.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-4">
              <div className="max-w-sm space-y-2">
                <Label htmlFor="ota-token">OTA token</Label>
                <Input
                  id="ota-token"
                  type="password"
                  autoComplete="off"
                  placeholder="Enter the token provisioned on the nodes"
                  value={token}
                  onChange={(event) => setToken(event.target.value)}
                />
              </div>
              <div className="flex items-center justify-between">
                <span className="text-xs text-muted-foreground">{wifiNodes.length} OTA-capable nodes online</span>
                <Button disabled={!canStart || !token || wifiNodes.length === 0} onClick={() => updateAll("ota")}>
                  {busy?.startsWith("ota-") ? <LoaderCircle className="animate-spin" /> : <Radio />}
                  Update all over Wi-Fi
                </Button>
              </div>
            </CardContent>
          </Card>
          <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
            {wifiNodes.map((node) => {
              const key = `ota-${node.port}`;
              return (
                <Card key={key} size="sm">
                  <CardHeader>
                    <CardTitle className="flex items-center justify-between">
                      <span>{nodeLabel(node)}</span><Badge variant="secondary">{node.role}</Badge>
                    </CardTitle>
                    <CardDescription className="font-mono">{node.ip_address}</CardDescription>
                  </CardHeader>
                  <CardContent>
                    {node.ip_address && <RunningFirmware ip={node.ip_address} />}
                    <Button className="w-full" variant="outline" disabled={!canStart || !token} onClick={() => ota(node)}>
                      {busy === key ? <LoaderCircle className="animate-spin" /> : <Radio />} Update this node
                    </Button>
                    <Result state={results[key]} />
                  </CardContent>
                </Card>
              );
            })}
          </div>
        </TabsContent>

        <TabsContent value="uart" className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>UART bootstrap / recovery</CardTitle>
              <CardDescription>
                Writes the bootloader, OTA partition table, initial OTA selector, and selected app. NVS is not erased, preserving IDs, Wi-Fi, and calibration.
              </CardDescription>
            </CardHeader>
            <CardContent className="flex items-center justify-between gap-4">
              <p className="text-xs text-muted-foreground">
                If automatic bootloader entry fails, hold BOOT, tap RESET, then retry.
              </p>
              <Button disabled={!canStart || uartNodes.length === 0} onClick={() => updateAll("uart")}>
                {busy?.startsWith("uart-") ? <LoaderCircle className="animate-spin" /> : <Cable />}
                Flash all UART nodes
              </Button>
            </CardContent>
          </Card>
          <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
            {uartNodes.map((node) => {
              const key = `uart-${node.port}`;
              return (
                <Card key={key} size="sm">
                  <CardHeader>
                    <CardTitle className="flex items-center justify-between">
                      <span>{nodeLabel(node)}</span><Badge variant="outline">{node.port}</Badge>
                    </CardTitle>
                    <CardDescription>ESP32-S3 UART recovery path</CardDescription>
                  </CardHeader>
                  <CardContent>
                    <Button className="w-full" variant="outline" disabled={!canStart} onClick={() => uart(node)}>
                      {busy === key ? <LoaderCircle className="animate-spin" /> : <Cable />} Flash this node
                    </Button>
                    <Result state={results[key]} />
                  </CardContent>
                </Card>
              );
            })}
          </div>
        </TabsContent>
      </Tabs>
    </div>
  );
}
