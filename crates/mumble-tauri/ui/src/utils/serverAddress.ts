export interface ParsedServerAddress {
  host: string;
  port?: number;
  username?: string;
}

export interface ResolvedServerTarget {
  host: string;
  port: number;
  username: string;
}

function parseValidPort(raw: string | undefined): number | undefined {
  if (!raw || !/^\d+$/.test(raw)) return undefined;
  const n = Number.parseInt(raw, 10);
  return n >= 1 && n <= 65535 ? n : undefined;
}

/**
 * Parse user-supplied server addresses such as `host`, `host:port`,
 * `[ipv6]:port`, or `mumble://[user@]host[:port][/...]`.
 */
export function parseServerAddress(input: string): ParsedServerAddress {
  const trimmed = input.trim();
  if (!trimmed) return { host: "" };

  if (/^mumble:\/\//i.test(trimmed)) {
    try {
      const normalized = trimmed.replace(/^mumble:\/\//i, "http://");
      const url = new URL(normalized);
      let host = url.hostname;
      if (host.startsWith("[") && host.endsWith("]")) {
        host = host.slice(1, -1);
      }
      const port = parseValidPort(url.port);
      const username = url.username ? decodeURIComponent(url.username) : undefined;
      return {
        host,
        ...(port !== undefined ? { port } : {}),
        ...(username ? { username } : {}),
      };
    } catch {
      return { host: trimmed };
    }
  }

  const bracketed = /^\[([^\]]+)\](?::(\d+))?$/.exec(trimmed);
  if (bracketed) {
    const port = parseValidPort(bracketed[2]);
    if (bracketed[2] !== undefined && port === undefined) {
      return { host: trimmed };
    }
    return {
      host: bracketed[1],
      ...(port !== undefined ? { port } : {}),
    };
  }

  const firstColon = trimmed.indexOf(":");
  if (firstColon > 0 && firstColon === trimmed.lastIndexOf(":")) {
    const hostPart = trimmed.slice(0, firstColon).trim();
    const portPart = trimmed.slice(firstColon + 1).trim();
    const port = parseValidPort(portPart);
    if (hostPart && port !== undefined) {
      return { host: hostPart, port };
    }
  }

  return { host: trimmed };
}

/**
 * Extract structured fields when the user pastes or blurs a `host:port` or
 * `mumble://` string into a host input. Returns `null` for plain hostnames.
 */
export function parseSplitAddressInput(raw: string): ParsedServerAddress | null {
  const parsed = parseServerAddress(raw);
  const hasScheme = /^mumble:\/\//i.test(raw.trim());
  if (parsed.port === undefined && !parsed.username && !hasScheme) {
    return null;
  }
  return parsed;
}

/** Resolve host, port, and username form values into final connection fields. */
export function resolveServerTarget(
  hostInput: string,
  portInput: string,
  usernameInput: string,
): ResolvedServerTarget {
  const parsed = parseServerAddress(hostInput);
  const host = parsed.host.trim();
  const validInputPort = parseValidPort(portInput.trim());
  const port = parsed.port ?? validInputPort ?? 64738;
  const username = usernameInput.trim() || parsed.username?.trim() || "";
  return { host, port, username };
}
