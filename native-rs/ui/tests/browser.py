#!/usr/bin/env python3
"""Native Rust UI acceptance test. Requires Playwright + Chromium and a built native app and UI.

python3 native-rs/ui/tests/browser.py /path/to/re-teledrive native-rs/ui/dist
No Telegram credentials, remote operations, mocked APIs, or access to an existing profile.
"""
from __future__ import annotations
import argparse
import contextlib
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import tempfile
import threading
import struct
import zlib
from playwright.sync_api import sync_playwright, expect


@contextlib.contextmanager
def service(binary: Path, assets: Path):
    with tempfile.TemporaryDirectory(prefix="teledrive-ui-") as tmp:
        profile = Path(tmp) / "profile"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("TELEGRAM_", "TG_"))}
        subprocess.run([binary, "init", profile], check=True, env=env)
        proc = subprocess.Popen([binary, "serve", "--profile", profile, "--assets", assets],
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        lines: queue.Queue[str] = queue.Queue()

        def pump():
            for line in proc.stdout:  # type: ignore[union-attr]
                if re.search(r"http://127\.0\.0\.1:\d+", line):
                    lines.put(line)
                    return
            lines.put("")

        threading.Thread(target=pump, daemon=True).start()
        try:
            msg = lines.get(timeout=30)
            m = re.search(r"http://127\.0\.0\.1:\d+", msg)
            assert m, "native host did not announce a loopback port"
            yield m.group(), Path(tmp)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def test(base, tmp, chromium, screens):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=chromium, headless=True)
        context = browser.new_context(accept_downloads=True, viewport={"width":1200, "height":800})
        outbounds = []
        def guard(route):
            if route.request.url.startswith(base + "/"):
                route.continue_()
            else:
                outbounds.append(route.request.url)
                route.abort()
        context.route("**/*", guard)
        page = context.new_page()
        failures = []
        page.on("pageerror", lambda ex: failures.append(str(ex)))
        page.goto(base + "/")
        done = lambda: expect(page.locator("#root")).to_have_attribute("aria-busy", "false")
        def action(op, key=None, scope=None):
            sel = f"[data-act='{op}']" + (f"[data-key='{key}']" if key is not None else "")
            loc = (scope or page).locator(sel).filter(visible=True).first
            loc.click()
            done()
        def nav(key):
            action("nav",key,page.locator("aside"))
        def menu(name):
            page.get_by_role("button",name="More actions: " + name,exact=True).click()
            expect(page.locator("dialog")).to_be_visible()
            done()
        def folder(name):
            action("new"); action("create_folder", scope=page.locator("dialog"))
            page.locator("#name").fill(name); page.locator("#name").press("Enter"); done()
            expect(page.get_by_role("button",name=name,exact=True)).to_be_visible()
        def shot(name):
            if screens:
                screens.mkdir(parents=True,exist_ok=True)
                page.screenshot(path=screens / (name + ".png"))
        try:
            expect(page.get_by_text("Your drive is empty")).to_be_visible()
            expect(page.get_by_text("Local catalog",exact=False).first).to_be_visible()
            done();folder("Studio");folder("Drafts")
            menu("Studio");action("rename",scope=page.locator("dialog"))
            page.locator("#name").fill("Work");page.locator("#name").press("Enter");done()
            menu("Work");action("star",scope=page.locator("dialog"))
            nav("starred");expect(page.get_by_role("button",name="Work",exact=True)).to_be_visible()
            nav("drive");menu("Drafts");action("move",scope=page.locator("dialog"))
            page.locator("dialog").get_by_role("button",name="Work",exact=True).click();done()
            action("move_here",scope=page.locator("dialog"))
            expect(page.get_by_role("button",name="Drafts",exact=True)).to_have_count(0)
            page.get_by_role("button",name="Work",exact=True).click();done()
            expect(page.get_by_role("button",name="Drafts",exact=True)).to_be_visible()
            action("crumb", "0")
            filename="notes-Δ & demo.txt"
            data="First line.\n<script>window.fixtureExecuted=true</script>\nПроверка.".encode()
            src=tmp / filename;src.write_bytes(data)
            action("new")
            with page.expect_file_chooser() as fc:
                page.locator("[data-act=load_file]").click()
            fc.value.set_files(str(src));done()
            expect(page.get_by_role("button",name=filename,exact=True)).to_be_visible()
            expect(page.locator("aside .storage")).to_contain_text(f"{len(data)} B")
            expect(page.locator("aside .storage small")).to_have_text("Local storage")
            shot("drive-desktop")
            page.get_by_role("button",name=filename,exact=True).click();done()
            expect(page.locator("dialog pre")).to_have_text(data.decode())
            assert page.evaluate("window.fixtureExecuted === undefined")
            action("close",scope=page.locator("dialog"))
            menu(filename)
            with page.expect_download() as download:
                page.locator("dialog [data-act=download_url]").click()
            dest=tmp/"downloaded";download.value.save_as(dest)
            assert dest.read_bytes()==data
            done()
            page.locator("#search").fill("notes-Δ");page.locator("#search").press("Enter");done()
            expect(page.get_by_role("button",name=filename,exact=True)).to_be_visible()
            expect(page.get_by_role("button",name="Work",exact=True)).to_have_count(0)
            nav("drive");menu(filename);action("archive",scope=page.locator("dialog"));nav("archived")
            menu(filename);action("archive",scope=page.locator("dialog"));nav("drive")
            menu(filename);action("trash",scope=page.locator("dialog"));action("confirm",scope=page.locator("dialog"));nav("trash")
            menu(filename);action("restore",scope=page.locator("dialog"));nav("drive")
            expect(page.get_by_role("button",name=filename,exact=True)).to_be_visible()
            action("grid");expect(page.locator(".cards .entry")).to_have_count(2)
            def upload_sample(name, payload):
                sample=tmp/name;sample.write_bytes(payload)
                action("new")
                with page.expect_file_chooser() as picked:
                    page.locator("dialog [data-act=load_file]").click()
                picked.value.set_files(str(sample));done()
                expect(page.get_by_role("button",name=name,exact=True)).to_be_visible()
            upload_sample("table.csv",b'Name,Value\nalpha,<em>inert</em>\n')
            page.get_by_role("button",name="table.csv",exact=True).click();done()
            expect(page.locator("dialog td").filter(has_text="<em>inert</em>")).to_be_visible()
            assert page.locator("dialog td em").count()==0
            action("close",scope=page.locator("dialog"))
            def chunk(tag,data):
                return struct.pack(">I",len(data))+tag+data+struct.pack(">I",zlib.crc32(tag+data))
            pixel=(b"\x89PNG\r\n\x1a\n" +chunk(b"IHDR",struct.pack(">IIBBBBB",1,1,8,2,0,0,0))
                   +chunk(b"IDAT",zlib.compress(b"\x00\x48\x69\x7a"))+chunk(b"IEND",b""))
            upload_sample("one-pixel.png",pixel)
            page.get_by_role("button",name="one-pixel.png",exact=True).click();done()
            page.wait_for_function("document.querySelector('dialog img.media')?.naturalWidth === 1")
            assert re.fullmatch(r"/media/[a-fA-F0-9]{32}",page.locator("dialog img.media").get_attribute("src"))
            page.keyboard.press("ArrowRight");done()
            expect(page.locator("dialog .rich-preview")).to_be_visible()
            expect(page.get_by_role("heading",name="table.csv")).to_be_visible()
            page.keyboard.press("Escape");done()
            # Real multi-selection and global shortcuts, using only local fixture data.
            action("list");page.get_by_role("button",name=filename,exact=True).click(modifiers=["Control"]);done()
            expect(page.get_by_role("checkbox",name="Select "+filename)).to_have_attribute("aria-checked","true")
            with page.expect_download() as via_keyboard:
                page.keyboard.press("Control+d")
            file_via_key=tmp/"downloaded-via-key";via_keyboard.value.save_as(file_via_key)
            assert file_via_key.read_bytes()==data
            done()
            page.keyboard.press("F2");done()
            page.locator("#name").fill("renamed.txt");page.locator("#name").press("Enter");done()
            page.get_by_role("checkbox",name="Select one-pixel.png").click();done()
            page.get_by_role("button",name="table.csv",exact=True).click(modifiers=["Shift"]);done()
            expect(page.locator(".selection-bar strong")).to_have_text("3 selected")
            page.get_by_role("button",name="Clear selection",exact=True).click();done()
            page.keyboard.press("Control+a");done()
            expect(page.locator(".selection-bar strong")).to_have_text("4 selected")
            page.keyboard.press("Escape");done()
            expect(page.locator(".selection-bar")).to_have_count(0)
            page.keyboard.press("?");done()
            expect(page.get_by_role("heading",name="Keyboard Shortcuts")).to_be_visible()
            page.keyboard.press("Escape");done()
            page.keyboard.press("Control+f");expect(page.locator("#search")).to_be_focused()
            page.keyboard.press("Escape")
            page.get_by_role("button",name="renamed.txt",exact=True).click(button="right");done()
            expect(page.locator("dialog")).to_be_visible()
            page.keyboard.press("Escape");done()
            page.get_by_role("checkbox",name="Select renamed.txt").click();done()
            page.get_by_role("checkbox",name="Select table.csv").click();done()
            expect(page.locator(".selection-bar strong")).to_have_text("2 selected")
            action("selection_action","star");expect(page.locator(".selection-bar")).to_have_count(0)
            nav("starred");expect(page.get_by_role("button",name="renamed.txt",exact=True)).to_be_visible()
            expect(page.get_by_role("button",name="table.csv",exact=True)).to_be_visible()
            nav("drive")
            page.get_by_role("checkbox",name="Select renamed.txt").click();done()
            page.get_by_role("checkbox",name="Select table.csv").click();done()
            action("selection_action","move")
            page.locator("#move-search").fill("no such folder")
            expect(page.locator("#move-empty")).to_be_visible()
            page.locator("#move-search").fill("work")
            expect(page.locator("#move-empty")).to_be_hidden()
            page.locator("dialog").get_by_role("button",name="Work",exact=True).click();done()
            action("move_here",scope=page.locator("dialog"))
            expect(page.get_by_role("button",name="renamed.txt",exact=True)).to_have_count(0)
            page.get_by_role("button",name="Work",exact=True).click();done()
            page.get_by_role("checkbox",name="Select renamed.txt").click();done()
            page.get_by_role("checkbox",name="Select table.csv").click();done()
            page.keyboard.press("Delete");done()
            expect(page.locator("dialog")).to_contain_text("2 items")
            action("selection_confirm",scope=page.locator("dialog"))
            nav("trash");page.keyboard.press("Control+a");done()
            expect(page.locator(".selection-bar strong")).to_have_text("2 selected")
            page.keyboard.press("Delete");done()
            expect(page.locator("dialog")).to_contain_text("cannot be undone")
            page.keyboard.press("Escape");done()
            expect(page.get_by_role("button",name="table.csv",exact=True)).to_be_visible()
            action("selection_action","restore");nav("drive")
            page.get_by_role("button",name="Work",exact=True).click();done()
            expect(page.get_by_role("button",name="table.csv",exact=True)).to_be_visible()
            nav("settings");action("section","appearance");action("setting","theme:dark")
            expect(page.locator("html")).to_have_attribute("data-theme","dark")
            action("section","language");page.locator("#language").select_option("ru");done()
            expect(page.locator("html")).to_have_attribute("lang","ru")
            page.reload();expect(page.locator("html")).to_have_attribute("lang","ru")
            expect(page.locator("html")).to_have_attribute("data-theme","dark")
            nav("settings");action("section","language");page.locator("#language").select_option("en");done()
            nav("drive");page.set_viewport_size({"width":390,"height":844})
            expect(page.locator(".mobile-nav")).to_be_visible()
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            page.get_by_role("checkbox",name="Select one-pixel.png").click();done()
            expect(page.locator(".selection-bar strong")).to_have_text("1 selected")
            shot("drive-mobile")
            page.get_by_role("button",name="Clear selection",exact=True).click();done()
            action("drawer");action("nav","trash",page.locator("aside"))
            expect(page.get_by_text("Trash is empty")).to_be_visible()
            assert not failures, failures
            assert not outbounds,outbounds
            print("OK: offline native account label, create/rename/move/star, folder breadcrumbs, streamed upload/download, inert text/CSV previews and tokenized image decode, search, archive/trash/restore, grid, native theme/language persistence, mobile drawer and touch selection, keyboard shortcuts/range/bulk workflow, sequential preview, no unexpected network or JS errors.")
        except Exception:
            print("Last visible screen:", page.locator("body").inner_text()[:2000], flush=True)
            print("Browser exceptions:", failures, flush=True)
            raise
        finally:
            context.close()
            browser.close()


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary",type=Path);p.add_argument("assets",type=Path)
    p.add_argument("--chromium",default=shutil.which("chromium"));p.add_argument("--screens",type=Path)
    a=p.parse_args()
    with service(a.binary.resolve(),a.assets.resolve()) as (base,tmp):
        test(base,tmp,a.chromium,a.screens)

if __name__=="__main__":
    main()
