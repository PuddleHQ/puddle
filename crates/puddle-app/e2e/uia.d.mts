// SPDX-License-Identifier: AGPL-3.0-or-later
import type { ChildProcess } from "node:child_process";

export type UiaReply = { ok: true; [key: string]: unknown };

export class Uia {
  static start(appPid: number): Promise<Uia>;
  static over(child: ChildProcess): Promise<Uia>;
  call(request: Record<string, unknown>, within?: number): Promise<UiaReply>;
  close(): void;
}

export function until<T>(
  what: string,
  probe: () => T | Promise<T>,
  within?: number,
  every?: number,
): Promise<NonNullable<Awaited<T>>>;
