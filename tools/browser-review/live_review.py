"""Read rendered client evidence from the browser review build."""


def state(page):
    return page.evaluate("JSON.parse(document.getElementById('client-evidence')?.textContent || '{}')")


def wait_state(page, expression, timeout=20000):
    return page.wait_for_function("() => { const state = JSON.parse(document.getElementById('client-evidence')?.textContent || '{}'); return " + expression + "; }", timeout=timeout).json_value()
