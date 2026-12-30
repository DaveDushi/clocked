import { DurableObject } from "cloudflare:workers";
import { ActivityPusher } from "./activity-push.js";
import { PhoneWaker } from "./device-push.js";
import { DEVICE_HEADER, type Part } from "./live.js";
import type { Env } from "./types";

const MAX_SOCKETS = 32;

/** One per user. Holds the live sockets and sends that user's Lock Screen updates and background pushes. */
export class LiveAccount extends DurableObject<Env> {
  private readonly activities = new ActivityPusher(this.env);
  private readonly phones = new PhoneWaker(this.env, this.ctx.storage);

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    // Answered by the runtime, so keepalives do not wake a hibernating object.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  /** The Worker has already authenticated this upgrade. */
  async fetch(req: Request): Promise<Response> {
    const deviceId = req.headers.get(DEVICE_HEADER);
    if (!deviceId) return new Response(null, { status: 400 });
    const open = this.open().sort((a, b) => a.deserializeAttachment() - b.deserializeAttachment());
    for (const ws of open.slice(0, Math.max(0, open.length - MAX_SOCKETS + 1))) ws.close(4000, "too many connections");

    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, [deviceId]);
    server.serializeAttachment(Date.now());
    // A revoke between the Worker's check and this accept found no socket to close.
    if (!await this.env.DB.prepare("SELECT 1 FROM api_token WHERE id = ?").bind(deviceId).first()) {
      server.close(4001, "signed out");
    }
    return new Response(null, { status: 101, webSocket: client });
  }

  notify(what: Part[], exceptDeviceId: string | null = null): void {
    const hint = JSON.stringify({ type: "changed", what });
    for (const ws of this.open()) {
      if (exceptDeviceId && this.ctx.getTags(ws).includes(exceptDeviceId)) continue;
      try { ws.send(hint); } catch { /* It dropped; the client reconnects and refreshes. */ }
    }
  }

  close(deviceId: string | null): void {
    for (const ws of this.open(deviceId)) ws.close(4001, "signed out");
  }

  push(userId: string, exceptDeviceId: string | null, urgent: boolean): Promise<void> {
    return this.activities.push(userId, exceptDeviceId, urgent);
  }

  wake(userId: string, exceptDeviceId: string | null): Promise<void> {
    return this.phones.wake(userId, exceptDeviceId);
  }

  alarm(): Promise<void> {
    return this.phones.due();
  }

  webSocketMessage(ws: WebSocket): void {
    ws.close(1008, "unexpected message");
  }

  webSocketClose(ws: WebSocket): void {
    // Finishes the handshake now. Without it a client's own close waits ten seconds.
    ws.close();
  }

  // getWebSockets can still return sockets that are closing.
  private open(deviceId?: string | null): WebSocket[] {
    return this.ctx.getWebSockets(deviceId ?? undefined).filter((ws) => ws.readyState === WebSocket.OPEN);
  }
}
