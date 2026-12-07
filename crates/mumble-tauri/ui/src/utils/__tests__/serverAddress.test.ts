import { describe, it, expect } from "vitest";
import { parseServerAddress, parseSplitAddressInput, resolveServerTarget } from "../serverAddress";

describe("parseServerAddress", () => {
  it("handles empty and whitespace-only input", () => {
    expect(parseServerAddress("")).toEqual({ host: "" });
    expect(parseServerAddress("   ")).toEqual({ host: "" });
  });

  it("parses plain hostnames and IPv4 addresses", () => {
    expect(parseServerAddress("mumble.example.com")).toEqual({
      host: "mumble.example.com",
    });
    expect(parseServerAddress("  192.168.1.10  ")).toEqual({
      host: "192.168.1.10",
    });
  });

  it("parses host:port", () => {
    expect(parseServerAddress("voice.example.com:10611")).toEqual({
      host: "voice.example.com",
      port: 10611,
    });
    expect(parseServerAddress("192.168.1.10:64738")).toEqual({
      host: "192.168.1.10",
      port: 64738,
    });
  });

  it("does not split on invalid ports", () => {
    expect(parseServerAddress("voice.example.com:0")).toEqual({
      host: "voice.example.com:0",
    });
    expect(parseServerAddress("voice.example.com:70000")).toEqual({
      host: "voice.example.com:70000",
    });
    expect(parseServerAddress("voice.example.com:abc")).toEqual({
      host: "voice.example.com:abc",
    });
  });

  it("handles bracketed IPv6 with and without port, and bare IPv6", () => {
    expect(parseServerAddress("[::1]:10611")).toEqual({
      host: "::1",
      port: 10611,
    });
    expect(parseServerAddress("[::1]")).toEqual({
      host: "::1",
    });
    expect(parseServerAddress("2001:db8::1")).toEqual({
      host: "2001:db8::1",
    });
  });

  it("parses mumble:// URLs with optional username, port, and path", () => {
    expect(parseServerAddress("mumble://voice.example.com:10611/Lobby")).toEqual({
      host: "voice.example.com",
      port: 10611,
    });
    expect(parseServerAddress("MUMBLE://Alice%20Bob@voice.example.com")).toEqual({
      host: "voice.example.com",
      username: "Alice Bob",
    });
    expect(parseServerAddress("mumble://[::1]:64739/Room")).toEqual({
      host: "::1",
      port: 64739,
    });
  });

  it("extracts split inputs only when port, username, or scheme is present", () => {
    expect(parseSplitAddressInput("mumble.example.com")).toBeNull();
    expect(parseSplitAddressInput("mumble.example.com:10611")).toEqual({
      host: "mumble.example.com",
      port: 10611,
    });
    expect(parseSplitAddressInput("mumble://voice.example.com")).toEqual({
      host: "voice.example.com",
    });
  });

  it("resolves form target with parsed address taking precedence over default port", () => {
    expect(resolveServerTarget("voice.example.com:10611", "64738", "Alice")).toEqual({
      host: "voice.example.com",
      port: 10611,
      username: "Alice",
    });
    expect(resolveServerTarget("voice.example.com", "10611", "Alice")).toEqual({
      host: "voice.example.com",
      port: 10611,
      username: "Alice",
    });
    expect(resolveServerTarget("voice.example.com", "invalid", "Alice")).toEqual({
      host: "voice.example.com",
      port: 64738,
      username: "Alice",
    });
  });
});
