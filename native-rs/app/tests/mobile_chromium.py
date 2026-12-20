"""Check the Android loopback session flow in real Chromium (not Android)."""
import json
import sys
from playwright.sync_api import sync_playwright

origin, launch = json.load(sys.stdin)
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=sys.argv[1], headless=True)
    page = browser.new_page()
    try:
        assert page.goto(origin).status == 403
        assert page.goto(launch).status == 200
        assert page.url == origin + "/"
        assert page.locator("body").inner_text() == "isolated mobile preview"
        assert page.reload().status == 200
        result = page.evaluate("""async () => (await fetch('/api', {method:'POST',
            headers:{'Content-Type':'application/json','X-Re-TeleDrive':'1'},
            body:JSON.stringify({action:'state'})})).json()""")
        assert result["mode"] == "local"
        no_cookie = browser.new_page()
        assert no_cookie.goto(origin).status == 403
    except Exception:
        # Some browser errors include the single-use URL. Don't echo it.
        sys.exit("Chromium loopback-session checks did not complete.")
    finally:
        browser.close()
