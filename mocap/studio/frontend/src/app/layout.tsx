import "./globals.css";
import { Sidebar } from "@/components/sidebar";
import { WebSocketProvider } from "@/components/ws-provider";
import { MetricsDrawer } from "@/components/metrics-drawer";

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <WebSocketProvider>
      <div className="flex min-h-screen bg-background text-foreground">
        <Sidebar />
        <main className="flex-1 overflow-auto p-6">{children}</main>
        <MetricsDrawer />
      </div>
    </WebSocketProvider>
  );
}
