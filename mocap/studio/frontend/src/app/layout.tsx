import "./globals.css";
import { Sidebar } from "@/components/sidebar";
import { WebSocketProvider } from "@/components/ws-provider";
import { MetricsDrawer } from "@/components/metrics-drawer";
import { ActivityDock } from "@/components/activity-dock";

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <WebSocketProvider>
      {/* h-screen, not min-h-screen: a page that wants to fill the window (the
        * Rerun viewer) needs an ancestor with a RESOLVED height. With
        * min-h-screen the height is unconstrained, so h-full and flex-1 inside
        * resolve against content and the viewer collapses; the page just
        * scrolled instead of filling. min-h-0 lets <main> shrink below its
        * content so its own overflow-auto still works for long pages. */}
      <div className="flex h-screen bg-background text-foreground">
        <Sidebar />
        <main className="min-h-0 flex-1 overflow-auto p-6">{children}</main>
        <MetricsDrawer />
        <ActivityDock />
      </div>
    </WebSocketProvider>
  );
}
