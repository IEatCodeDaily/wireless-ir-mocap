"use client";

import { useState } from "react";
import { useStore } from "@/lib/store";
import { api, type NodeState } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from "@/components/ui/table";
import {
  Usb, Wifi, RefreshCw, Camera, CircleAlert, CircleCheckBig, Radar, Lightbulb,
  Play, Square, Upload, LoaderCircle, Timer,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { PageHeader } from "@/components/page-header";

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function syncBadge(node: NodeState) {
  // The FTM responder is the clock reference: it has no model of its own.
  if (node.role === "MASTER" || node.role === "RESPONDER") return <Badge variant="outline">{node.role === "RESPONDER" ? "clock ref" : "hub"}</Badge>;
  if (node.sync_age_ms != null && (node.sync_age_ms < 0 || node.sync_age_ms > 30000))
    return <Badge variant="destructive">sync stale</Badge>;
  if (!node.sync_valid || node.r2 === null)
    return <Badge variant="secondary">no sync</Badge>;
  const ppm = Math.abs(node.drift_ppm ?? 999);
  if (ppm < 20 && node.r2 > 0.9999)
    return <Badge className="bg-emerald-600/20 text-emerald-400 tabular-nums">±{ppm.toFixed(1)}ppm</Badge>;
  if (ppm < 50)
    return <Badge className="bg-amber-500/15 text-amber-400 tabular-nums">±{ppm.toFixed(1)}ppm</Badge>;
  return <Badge variant="destructive" className="tabular-nums">±{ppm.toFixed(0)}ppm</Badge>;
}

function ConnectionBadge({ node }: { node: NodeState }) {
  if (node.connection === "both")
    return <Badge variant="outline" title="Commands prefer USB and fall back to Wi-Fi"><Usb /> USB + Wi-Fi</Badge>;
  if (node.connection === "usb") return <Badge variant="outline"><Usb /> USB</Badge>;
  if (node.connection === "wifi") return <Badge variant="secondary"><Wifi /> Wi-Fi only</Badge>;
  return <Badge variant="secondary"><CircleAlert /> unavailable</Badge>;
}

export function NodeTable() {
  const nodes = useStore((s) => s.nodes);
  const setNodes = useStore((s) => s.setNodes);
  const [busy, setBusy] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [cmdOut, setCmdOut] = useState<Record<string, string>>({});
  const [scanError, setScanError] = useState("");
  const [otaNode, setOtaNode] = useState<NodeState | null>(null);
  const [otaFile, setOtaFile] = useState<File | null>(null);
  const [otaToken, setOtaToken] = useState("");
  const [otaError, setOtaError] = useState("");

  async function scanNetwork() {
    setScanning(true);
    setScanError("");
    try {
      const fresh = await api.refreshNodes();
      setNodes(fresh);
    } catch (error: unknown) {
      setScanError(errorMessage(error));
    } finally {
      setScanning(false);
    }
  }

  async function doAction(port: string, fn: () => Promise<string>) {
    setBusy(port);
    try {
      const result = await fn();
      setCmdOut((p) => ({ ...p, [port]: result }));
    } catch (error: unknown) {
      setCmdOut((p) => ({ ...p, [port]: `Error: ${errorMessage(error)}` }));
    } finally {
      setBusy(null);
    }
  }

  async function uploadFirmware() {
    if (!otaNode?.ip_address || !otaFile) return;
    setBusy(otaNode.port);
    setOtaError("");
    try {
      const result = await api.otaFirmware(
        otaNode.ip_address,
        otaFile,
        otaToken,
        otaNode.node_id,
      );
      setCmdOut((p) => ({
        ...p,
        [otaNode.port]: `via Wi-Fi ${otaNode.ip_address}\n${result}`,
      }));
      setOtaNode(null);
      setOtaFile(null);
    } catch (error: unknown) {
      setOtaError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function runCommand(port: string, cmd: string) {
    setBusy(port);
    try {
      const r = await api.rawCommand(port, cmd);
      setCmdOut((p) => ({ ...p, [port]: r }));
    } catch (error: unknown) {
      setCmdOut((p) => ({ ...p, [port]: `Error: ${errorMessage(error)}` }));
    } finally {
      setBusy(null);
    }
  }

  // GPIO timesync test: mode is broadcast over MLAN, so sending it to one
  // online node switches the whole fleet. GPIO 2 toggles once per predicted
  // global second (50 ms high / 50 ms low) while the clock model is valid.
  const fleetNode = nodes.find((n) => n.online)?.port;
  async function fleetMode(cmd: string, label: string) {
    if (!fleetNode || busy) return;
    setBusy(fleetNode);
    try {
      const r = await api.rawCommand(fleetNode, cmd);
      setCmdOut((p) => ({ ...p, [fleetNode]: `fleet ${label}\n${r}` }));
    } catch (error: unknown) {
      setCmdOut((p) => ({ ...p, [fleetNode]: `Error: ${errorMessage(error)}` }));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="space-y-4">
      <PageHeader title="Nodes" description={`${nodes.filter((n) => n.online).length} online · ${nodes.length} detected`}>
          <Button
            variant="outline"
            disabled={!fleetNode || busy !== null}
            title="Broadcast mode timesync: every node toggles the strobe GPIO once per predicted global second (logic-analyzer clock-skew test)"
            onClick={() => fleetMode("mode timesync", "mode timesync")}
          >
            <Timer className="mr-2 h-4 w-4" /> Timesync 1 Hz
          </Button>
          <Button
            variant="outline"
            disabled={!fleetNode || busy !== null}
            title="Broadcast mode off: stop all GPIO activity and idle the fleet"
            onClick={() => fleetMode("mode off", "mode off")}
          >
            <Square className="mr-2 h-4 w-4" /> Idle fleet
          </Button>
          <Button variant="outline" onClick={scanNetwork} disabled={scanning}>
            <Radar className="mr-2 h-4 w-4" />
            {scanning ? "Scanning…" : "Refresh devices"}
          </Button>
      </PageHeader>

      <div className="rounded-lg border border-border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="w-24">Port</TableHead>
              <TableHead className="w-16">ID</TableHead>
              <TableHead>Role</TableHead>
              <TableHead className="w-36">Connection</TableHead>
              <TableHead>Sync</TableHead>
              <TableHead className="w-32">Camera</TableHead>
              <TableHead>Actions</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {nodes.length === 0 && (
              <TableRow>
                <TableCell colSpan={7} className="text-center text-muted-foreground py-8">
                  Scanning USB for ESP32-S3 nodes…
                </TableCell>
              </TableRow>
            )}
            {nodes.map((node) => (
              <TableRow
                key={node.port}
                className={cn(!node.online && "opacity-50")}
              >
                <TableCell className="font-mono font-medium">
                  {node.port}
                  {/* Wi-Fi ports already are net@<ip>; show the IP only when it adds information. */}
                  {node.ip_address && node.port !== `net@${node.ip_address}` && (
                    <div className="text-xs font-normal text-muted-foreground">{node.ip_address}</div>
                  )}
                </TableCell>
                <TableCell className="font-mono">
                  {node.node_id ?? "—"}
                  {/* The board name is its MAC suffix; the id is only a slot and can collide on spares. */}
                  {node.mac && <div className="text-xs text-muted-foreground" title={node.mac}>{node.mac.slice(-4).toUpperCase()}</div>}
                  {node.node_id != null && nodes.some((other) => other !== node && other.node_id === node.node_id && other.mac !== node.mac) && (
                    <Badge variant="destructive" title="Two boards hold this id. Give the spare a free id before mounting it.">id clash</Badge>
                  )}
                </TableCell>
                <TableCell>
                  <div className="flex flex-col items-start gap-1">
                    <Badge
                      variant={node.role === "MASTER" ? "default" : "secondary"}
                    >
                      {node.role}
                    </Badge>
                    {node.firmware_protocol === null && (
                      <Badge className="bg-amber-500/15 text-amber-400">
                        legacy firmware
                      </Badge>
                    )}
                  </div>
                </TableCell>
                <TableCell>
                  <ConnectionBadge node={node} />
                </TableCell>
                <TableCell>{syncBadge(node)}</TableCell>
                <TableCell>
                  {node.camera_running ? (
                    <span className="flex items-center gap-1 text-xs text-green-400">
                      <Camera className="h-3 w-3" /> on
                    </span>
                  ) : (
                    <span className="text-xs text-muted-foreground">off</span>
                  )}
                </TableCell>
                <TableCell>
                  <div className="flex w-[300px] flex-wrap gap-1.5">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port}
                      aria-label={`Identify ${node.port}`}
                      title="Blink the configured identify/strobe output"
                      onClick={() =>
                        doAction(node.port, () => api.identify(node.port))
                      }
                    >
                      <Lightbulb /> Identify
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port}
                      aria-label={`Detect camera on ${node.port}`}
                      onClick={() => runCommand(node.port, "cam detect")}
                    >
                      <Camera /> Detect camera
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port}
                      aria-label={`Start TCP grayscale camera on ${node.port}`}
                      title="TCP supports raw grayscale only; the Camera page prefers native USB"
                      onClick={() => runCommand(node.port, "cam on vga gray")}
                    >
                      <Play /> TCP gray
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port}
                      aria-label={`Stop camera on ${node.port}`}
                      onClick={() => runCommand(node.port, "cam off")}
                    >
                      <Square /> Stop camera
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port}
                      aria-label={`Restart ${node.port}`}
                      title={`Restart ${node.port}`}
                      onClick={() =>
                        doAction(node.port, () => api.restartNode(node.port))
                      }
                    >
                      <RefreshCw /> Restart
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy === node.port || !node.ip_address || node.firmware_protocol !== 1}
                      title={
                        node.firmware_protocol !== 1
                          ? "Current firmware protocol v1 is required for OTA"
                          : node.ip_address
                            ? "Upload firmware directly over Wi-Fi"
                            : "Wi-Fi IP required for OTA"
                      }
                      onClick={() => {
                        setOtaError("");
                        setOtaFile(null);
                        setOtaNode(node);
                      }}
                    >
                      <Upload /> Wi-Fi update
                    </Button>
                  </div>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>

      {/* Scan error */}
      {scanError && (
        <div className="rounded-md border border-red-600/30 bg-red-600/10 p-2 text-sm text-red-400">
          {scanError}
        </div>
      )}

      {/* Command output panel */}
      {Object.keys(cmdOut).length > 0 && (
        <div className="space-y-2">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-medium">Console output</h3>
            <Button size="sm" variant="ghost" className="h-6 text-xs"
              onClick={() => setCmdOut({})}>
              clear
            </Button>
          </div>
          {Object.entries(cmdOut).map(([port, out]) => (
            <div key={port} className="rounded-md border border-border bg-muted/30 p-3">
              <div className="mb-1 flex items-center gap-2 text-xs text-muted-foreground">
                {out.startsWith("Error:") ? (
                  <CircleAlert className="h-3 w-3 text-red-500" />
                ) : (
                  <CircleCheckBig className="h-3 w-3 text-green-500" />
                )}
                <span className="font-mono">{port}</span>
              </div>
              <pre className="text-xs font-mono whitespace-pre-wrap text-muted-foreground max-h-40 overflow-y-auto">
                {out}
              </pre>
            </div>
          ))}
        </div>
      )}

      <Dialog open={otaNode !== null} onOpenChange={(open) => !open && setOtaNode(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Update {otaNode?.port} over Wi-Fi</DialogTitle>
            <DialogDescription>
              Upload an ESP-IDF application binary directly to {otaNode?.ip_address}:8082.
              The node validates it, switches OTA slots, and restarts.
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="ota-firmware">Application binary</Label>
              <Input
                id="ota-firmware"
                type="file"
                accept=".bin,application/octet-stream"
                onChange={(event) => setOtaFile(event.target.files?.[0] ?? null)}
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="ota-token">OTA token</Label>
              <Input
                id="ota-token"
                type="password"
                autoComplete="off"
                placeholder="Enter the provisioned OTA token"
                value={otaToken}
                onChange={(event) => setOtaToken(event.target.value)}
              />
            </div>
            {otaError && (
              <div className="rounded-md border border-red-600/30 bg-red-600/10 p-2 text-sm text-red-400">
                {otaError}
              </div>
            )}
          </div>
          <DialogFooter showCloseButton>
            <Button
              onClick={uploadFirmware}
              disabled={!otaFile || !otaToken || busy === otaNode?.port}
            >
              {busy === otaNode?.port ? <LoaderCircle className="animate-spin" /> : <Upload />}
              {busy === otaNode?.port ? "Uploading…" : "Upload and restart"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
