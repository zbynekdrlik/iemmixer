import { test, expect } from "./support/fixtures";
import { openPage } from "./support/session";

test.describe("Site links from the site config", () => {
  test("GET /api/site returns the test site's LAN URL and public host", async ({ request }) => {
    const site = await (await request.get("/api/site")).json();
    expect(site).toEqual({ lan_url: "http://10.0.0.10", public_host: "mixer.example.org" });
  });

  test("the member banner points at the configured LAN URL while the tunnel is down", async ({ page }) => {
    // CI runs no cloudflared, so the tunnel watchdog reports Down after its first poll.
    const members = (await (await page.request.get("/api/members")).json()) as Array<{ id: string }>;
    const member = members.find((m) => m.id !== "engineer")!.id;
    await openPage(page, member);
    await expect(page.getByTestId("tunnel-banner")).toContainText("http://10.0.0.10", { timeout: 15000 });
  });
});
