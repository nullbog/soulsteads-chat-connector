"""Account-free browser check for the standalone browser connector.

Build the web_chat example, then pass its executable path. Install Playwright
and its Chromium browser first, or set CHROMIUM_EXECUTABLE explicitly.
"""

import argparse
import os
from pathlib import Path
import re
import signal
import subprocess
from playwright.sync_api import expect, sync_playwright

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("example", type=Path)
binary = parser.parse_args().example.resolve(strict=True)
chrome = os.environ.get("CHROMIUM_EXECUTABLE")
env={**os.environ,"WEB_CHAT_PORT":"0","WEB_CHAT_FIXTURE_TOOLS":"1"}
with subprocess.Popen([binary], env=env, stderr=subprocess.PIPE, text=True, start_new_session=True) as proc:
    try:
        line=proc.stderr.readline()
        base=re.search(r"http://127\.0\.0\.1:\d+",line).group()
        with sync_playwright() as pw:
            browser=pw.chromium.launch(executable_path=chrome,args=["--no-sandbox"])
            for index,(width,height) in enumerate([(390,780),(1280,720)]):
                ctx=browser.new_context(viewport={"width":width,"height":height})
                p=ctx.new_page()
                errors=[]
                p.on("pageerror",lambda error: errors.append(str(error)))
                p.goto(base)
                expect(p.locator('article[data-role="assistant"]')).to_have_count(index * 2)
                previous=index * 2
                replies=p.locator('article[data-role="assistant"]')
                value=f"<b>plain {width}</b>"
                p.locator("#message").fill(value)
                p.locator('#composer button').click()
                p.locator("#typing").wait_for(state="visible")
                tool=replies.nth(previous)
                expect(tool).to_contain_text("Terminal — running")
                expect(tool).to_contain_text("cargo test --locked")
                expect(p.get_by_text("fixture input should stay hidden", exact=False)).to_have_count(0)
                tool_id=tool.get_attribute("data-id")
                assert tool_id
                expect(p.locator(f'article[data-id="{tool_id}"]')).to_contain_text("Terminal — completed")
                preview=replies.nth(previous+1)
                expect(preview.locator(".message-body")).to_have_text("Pong.")
                preview_id=preview.get_attribute("data-id")
                assert preview_id
                expect(p.locator(f'article[data-id="{preview_id}"]')).to_contain_text(
                    "The local demo received your message."
                )
                expect(p.locator('article[data-role="assistant"]')).to_have_count(previous+2)
                assert p.locator('article[data-role="assistant"]').last.locator(".message-body b").inner_text()=="Pong."
                assert p.locator('article[data-role="user"]').last.locator(".message-body").inner_text()==value
                expect(p.get_by_text("fixture input should stay hidden", exact=False)).to_have_count(0)
                expect(p.get_by_text("fixture output should stay hidden", exact=False)).to_have_count(0)
                assert p.evaluate("document.documentElement.scrollWidth <= innerWidth")
                p.reload()
                p.get_by_text("The local demo received your message.",exact=False).nth(index).wait_for()
                expect(replies).to_have_count(previous+2)
                expect(p.locator(f'article[data-id="{tool_id}"]')).to_contain_text("Terminal — completed")
                assert not errors
                print(f"{width}x{height}: typing, in-place tool status with hidden input/output, formatted single reply, literal inbound text, refresh and layout passed",flush=True)
                ctx.close()
            browser.close()
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid,signal.SIGTERM)
