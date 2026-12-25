/**
 * Unit tests for MarkdownInput IME composition guard / accessible labeling
 * and Modal keyboard focus trap / restoration behaviour.
 */

import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import MarkdownInput from "../chat/markdown/MarkdownInput";
import { Modal } from "../elements/Modal";

describe("MarkdownInput IME and accessibility", () => {
  it("applies ariaLabel to the underlying textarea", () => {
    render(
      <MarkdownInput
        value=""
        onChange={vi.fn()}
        onSubmit={vi.fn()}
        placeholder="写消息…"
        ariaLabel="发送频道消息"
      />,
    );
    expect(screen.getByRole("textbox", { name: "发送频道消息" })).toBeTruthy();
  });

  it("submits on plain Enter but not on Shift+Enter", () => {
    const onSubmit = vi.fn();
    render(
      <MarkdownInput
        value="你好"
        onChange={vi.fn()}
        onSubmit={onSubmit}
        ariaLabel="消息输入框"
      />,
    );
    const textbox = screen.getByRole("textbox", { name: "消息输入框" });

    fireEvent.keyDown(textbox, { key: "Enter", shiftKey: true });
    expect(onSubmit).not.toHaveBeenCalled();

    fireEvent.keyDown(textbox, { key: "Enter" });
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it("does not submit on Enter while IME composition is active", () => {
    const onSubmit = vi.fn();
    render(
      <MarkdownInput
        value="nihao"
        onChange={vi.fn()}
        onSubmit={onSubmit}
        ariaLabel="消息输入框"
      />,
    );
    const textbox = screen.getByRole("textbox", { name: "消息输入框" });

    // Start IME composition (e.g. Chinese pinyin candidate confirmation)
    fireEvent.compositionStart(textbox);
    fireEvent.keyDown(textbox, { key: "Enter" });
    expect(onSubmit).not.toHaveBeenCalled();

    // End composition -> normal Enter submits again
    fireEvent.compositionEnd(textbox);
    fireEvent.keyDown(textbox, { key: "Enter" });
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it("ignores Enter when native isComposing or keyCode 229 is set", () => {
    const onSubmit = vi.fn();
    render(
      <MarkdownInput
        value="测试"
        onChange={vi.fn()}
        onSubmit={onSubmit}
        ariaLabel="消息输入框"
      />,
    );
    const textbox = screen.getByRole("textbox", { name: "消息输入框" });

    fireEvent.keyDown(textbox, { key: "Enter", isComposing: true });
    fireEvent.keyDown(textbox, { key: "Enter", keyCode: 229 });
    expect(onSubmit).not.toHaveBeenCalled();
  });
});

describe("Modal focus trap and stacking", () => {
  it("moves focus into modal on mount, traps Tab/Shift+Tab, and restores focus on unmount", () => {
    const trigger = document.createElement("button");
    trigger.textContent = "Open";
    document.body.appendChild(trigger);
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    const onClose = vi.fn();
    const { unmount } = render(
      <Modal onClose={onClose}>
        <div role="dialog" aria-modal="true" aria-label="测试弹窗">
          <button type="button">First</button>
          <button type="button">Last</button>
        </div>
      </Modal>,
    );

    const first = screen.getByRole("button", { name: "First" });
    const last = screen.getByRole("button", { name: "Last" });

    // Initial focus moves to first focusable control
    expect(document.activeElement).toBe(first);

    // Shift+Tab from first wraps to last
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);

    // Tab from last wraps back to first
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(first);

    // Unmounting restores focus to trigger
    unmount();
    expect(document.activeElement).toBe(trigger);
    trigger.remove();
  });

  it("closes only the topmost modal on Escape", () => {
    const onCloseOuter = vi.fn();
    const onCloseInner = vi.fn();

    render(
      <>
        <Modal onClose={onCloseOuter}>
          <div role="dialog" aria-modal="true" aria-label="外层弹窗">
            <button type="button">Outer Btn</button>
          </div>
        </Modal>
        <Modal onClose={onCloseInner}>
          <div role="dialog" aria-modal="true" aria-label="内层弹窗">
            <button type="button">Inner Btn</button>
          </div>
        </Modal>
      </>,
    );

    fireEvent.keyDown(document, { key: "Escape" });
    expect(onCloseInner).toHaveBeenCalledTimes(1);
    expect(onCloseOuter).not.toHaveBeenCalled();
  });
});
