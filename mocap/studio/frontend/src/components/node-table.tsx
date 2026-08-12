"use client";

import { useState } from "react";
import { useStore } from "@/lib/store";
import { api, type NodeState } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from "@/components/ui/table";
import {
  Usb, Wifi, RefreshCw, Camera, CircleAlert, CircleCheckBig, Radar, Lightbulb,
} from "lucide-react";
import { cn } from "@/lib/utils";

function syncBadge(node: NodeState) {
  if (node.role === "MASTER") return <Badge variant="outline">hub</Badge>;
  if (!node.sync_valid || node.r2 === null)
    return <Badge variant="secondary">no sync</Badge>;
  const ppm = Math.abs(node.drift_ppm ?? 999);
  if (ppm < 20 && node.r2 > 0.9999)
    return <Badge className="bg-green-600">±{ppm.toFixed(1)}ppm</Badge>;
  if (ppm < 50)
    return <Badge className="bg-amber-600">±{ppm.toFixed(1)}ppm</Badge>;
  return <Badge className="bg-red-600">±{ppm.toFixed(0)}ppm</Badge>;
}

function ConnectionIcon({ node }: { node: NodeState }) {
  if (node.connection === "both")
    return <span className="flex gap-1"><Usb className="h-3.5 w-3.5" /><Wifi className="h-3.5 w-3.5" /></span>;
  if (node.connection === "usb") return <Usb className="h-3.5 w-3.5" />;
  if (node.connection === "wifi") return <Wifi className="h-3.5 w-3.5" />;
  return <CircleAlert className="h-3.5 w-3.5 text-muted-foreground" />;
}

export function NodeTable() {
  const nodes = useStore((s) => s.nodes);
  const setNodes = useStore((s) => s.setNodes);
  const [busy, setBusy] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [cmdOut, setCmdOut] = useState<Record<string, string>>({});
  const [scanError, setScanError] = useState("");

  async function scanNetwork() {
    setScanning(true);
    setScanError("");
    try {
      // Rust backend auto-polls every 5s; this forces a manual refresh of the
      // current snapshot (list_nodes reads the live registry).
      const fresh = await api.getNodes();
      setNodes(fresh);
    } catch (e: any) {
      setScanError(e.message || String(e));
    } finally {
      setScanning(false);
    }
  }

  async function doAction(port: string, fn: () => Promise<any>) {
    setBusy(port);
    try {
      await fn();
    } catch (e: any) {
      setCmdOut((p) => ({ ...p, [port]: `Error: ${e.message}` }));
    } finally {
      setBusy(null);
    }
  }

  async function runCommand(port: string, cmd: string) {
    setBusy(port);
    try {
      const r = await api.rawCommand(port, cmd);
      setCmdOut((p) => ({ ...p, [port]: r }));
    } catch (e: any) {
      setCmdOut((p) => ({ ...p, [port]: `Error: ${e.message}` }));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Nodes</h1>
          <p className="text-sm text-muted-foreground">
            {nodes.filter((n) => n.online).length} online · {nodes.length} detected
          </p>
        </div>
        <Button variant="outline" onClick={scanNetwork} disabled={scanning}>
          <Radar className="mr-2 h-4 w-4" />
          {scanning ? "Scanning…" : "Scan network"}
        </Button>
      </div>

      <div className="rounded-lg border border-border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="w-24">Port</TableHead>
              <TableHead className="w-16">ID</TableHead>
              <TableHead>Role</TableHead>
              <TableHead className="w-20">Conn</TableHead>
              <TableHead>Sync</TableHead>
              <TableHead>IP Address</TableHead>
              <TableHead className="w-32">Camera</TableHead>
              <TableHead className="w-48">Actions</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {nodes.length === 0 && (
              <TableRow>
                <TableCell colSpan={8} className="text-center text-muted-foreground py-8">
                  Scanning USB for ESP32-S3 nodes…
                </TableCell>
              </TableRow>
            )}
            {nodes.map((node) => (
              <TableRow
                key={node.port}
                className={cn(!node.online && "opacity-50")}
              >
                <TableCell className="font-mono font-medium">{node.port}</TableCell>
                <TableCell className="font-mono">
                  {node.node_id ?? "—"}
                </TableCell>
                <TableCell>
                  <Badge
                    variant={node.role === "MASTER" ? "default" : "secondary"}
                  >
                    {node.role}
                  </Badge>
                </TableCell>
                <TableCell>
                  <div className="flex items-center gap-1">
                    <ConnectionIcon node={node} />
                  </div>
                </TableCell>
                <TableCell>{syncBadge(node)}</TableCell>
                <TableCell>
                  {node.ip_address ? (
                    <span className="font-mono text-xs text-muted-foreground">
                      {node.ip_address}
                    </span>
                  ) : (
                    <span className="text-xs text-muted-foreground/50">—</span>
                  )}
                </TableCell>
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
                  <div className="flex flex-wrap gap-1">
                    <Button
                      size="sm"
                      variant="ghost"
                      className="h-7 text-xs"
                      disabled={busy === node.port}
                      aria-label={`Identify ${node.port}`}
                      title="Blink the onboard LED"
                      onClick={() =>
                        doAction(node.port, () => api.identify(node.port))
                      }
                    >
                      <Lightbulb className="h-3 w-3" />
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 text-xs"
                      disabled={busy === node.port}
                      aria-label={`Detect camera on ${node.port}`}
                      onClick={() => runCommand(node.port, "cam detect")}
                    >
                      detect
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 text-xs"
                      disabled={busy === node.port}
                      aria-label={`Start camera on ${node.port}`}
                      onClick={() => runCommand(node.port, "cam on vga")}
                    >
                      cam on
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 text-xs"
                      disabled={busy === node.port}
                      aria-label={`Stop camera on ${node.port}`}
                      onClick={() => runCommand(node.port, "cam off")}
                    >
                      cam off
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="h-7 text-xs"
                      disabled={busy === node.port}
                      aria-label={`Restart ${node.port}`}
                      title={`Restart ${node.port}`}
                      onClick={() =>
                        doAction(node.port, () => api.restartNode(node.port))
                      }
                    >
                      <RefreshCw className="h-3 w-3" />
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
    </div>
  );
}
