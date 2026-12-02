"""Isolated paint-wait regressions; these are not native GUI renderer tests."""

import argparse
import json

from playwright.sync_api import sync_playwright

from review import click, search, text_at
from rtc_ui_review import FIND_NUMERIC_FIELD


def run(chromium):
    entry = {"text": "Target", "x": 50, "y": 36, "left": 20,
        "right": 80, "top": 20, "bottom": 52,
        "clip_left": 0, "clip_right": 400, "clip_top": 0, "clip_bottom": 300}
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=chromium, headless=True)
        try:
            page = browser.new_page(viewport={"width": 400, "height": 300})
            page.set_content('<script id="paint-evidence" type="application/json"></script>')
            page.evaluate("({entry}) => {"
                "window.targetVisible = false;"
                "const evidence = document.getElementById('paint-evidence');"
                "evidence.textContent = JSON.stringify([{...entry, clip_bottom: 25}]);"
                "setTimeout(() => { window.targetVisible = true;"
                "evidence.textContent = JSON.stringify([entry]); }, 500); }", {"entry": entry})
            assert text_at(page, "Target")["y"] == 36
            assert page.evaluate("window.targetVisible === true")
            print(json.dumps({"clipped_center_wait": True}), flush=True)
            # A global Settings menu must not masquerade as the panel heading.
            page.set_viewport_size({"width": 1000, "height": 300})
            menu = {**entry, "text": "Settings", "y": 18, "left": 40}
            target = {**entry, "x": 300, "y": 120, "left": 280, "right": 320,
                      "clip_right": 1000}
            for heading in [None, {**entry, "text": "Settings", "x": 800, "left": 780, "y": 90},
                            {**entry, "text": "Settings", "x": 30, "left": 10, "y": 220}]:
                entries = [menu, target] + ([heading] if heading else [])
                page.evaluate("entries => document.getElementById('paint-evidence').textContent = JSON.stringify(entries)", entries)
                assert text_at(page, "Target", side="display")["x"] == 300
            print(json.dumps({"settings_menu_is_not_sidebar": True}), flush=True)
            # A full-width workspace has no inferred 350px sidebar.
            wide_target = {**target, "x": 900, "left": 880, "right": 920}
            page.evaluate("entries => document.getElementById('paint-evidence').textContent = JSON.stringify(entries)",
                          [menu, wide_target])
            assert text_at(page, "Target", side="display")["x"] == 900
            print(json.dumps({"full_width_display_controls": True}), flush=True)
            # A neighboring DM colorbar can be vertically closer than the editable row.
            proposed = {**entry, "text": "Proposed", "x": 620, "y": 286,
                        "left": 590, "right": 650, "clip_left": 580,
                        "clip_right": 750, "clip_bottom": 500}
            value = {**proposed, "text": "-0.295", "x": 620, "y": 322}
            colorbar = {**proposed, "text": "0.4", "x": 920, "y": 312,
                        "left": 900, "right": 940, "clip_left": 880, "clip_right": 980}
            page.evaluate("entries => document.getElementById('paint-evidence').textContent = JSON.stringify(entries)",
                          [proposed, value, colorbar])
            field = page.evaluate(FIND_NUMERIC_FIELD,
                {"labelText": "Proposed", "proposal": True, "width": 1000, "height": 500})
            assert field["text"] == "-0.295", field
            print(json.dumps({"numeric_field_excludes_neighbor_colorbar": True}), flush=True)
            # Mixed transactions add tall artifact rows before the composer.
            earlier = {**value, "text": "-0.3"}
            composer = {**value, "text": "-0.299", "y": 420}
            page.evaluate("entries => document.getElementById('paint-evidence').textContent = JSON.stringify(entries)",
                          [proposed, earlier, composer, colorbar])
            field = page.evaluate(FIND_NUMERIC_FIELD,
                {"labelText": "Proposed", "proposal": True, "width": 1000, "height": 500})
            assert field["text"] == "-0.299", field
            print(json.dumps({"mixed_transaction_composer": True}), flush=True)
            # Locate the actual navigation input below Workspace as header height
            # changes. A different header control occupies the retired fixed row.
            for heading_top in [40, 80, 150]:
                page.set_content(f"""<div id="workspace" style="position:absolute;left:8px;top:{heading_top}px;height:18px">Workspace</div>
                    <input id="search" value="Mirror" placeholder="Search panels and bindings"
                        style="position:absolute;left:12px;top:{heading_top+24}px;width:200px;height:20px">
                    <script id="paint-evidence" type="application/json"></script>
                    <script>(() => {{
                    const heading=document.getElementById('workspace'), input=document.getElementById('search');
                    function paint() {{
                        const entry=(element,text)=>{{const r=element.getBoundingClientRect();
                            return {{text,x:(r.left+r.right)/2,y:(r.top+r.bottom)/2,left:r.left,right:r.right,
                                top:r.top,bottom:r.bottom,clip_left:8,clip_right:228,clip_top:{heading_top},clip_bottom:300}};}};
                        document.getElementById('paint-evidence').textContent=JSON.stringify([
                            {{text:'Connect',x:80,y:66,left:40,right:120,top:58,bottom:74,
                                clip_left:0,clip_right:1000,clip_top:0,clip_bottom:300}},
                            entry(heading,'Workspace'),entry(input,input.value||input.placeholder)]);
                    }}
                    input.addEventListener('input',paint);input.addEventListener('pointerup',paint);paint();
                    if ({heading_top}===150) {{
                        const focus=document.createElement('script');focus.id='client-evidence';focus.type='application/json';
                        focus.textContent=JSON.stringify({{text_edit_focused:false}});document.body.append(focus);
                        input.addEventListener('focus',()=>focus.textContent=JSON.stringify({{text_edit_focused:true}}));
                        const menu=document.createElement('div');menu.style='position:fixed;inset:0;';document.body.append(menu);
                        menu.addEventListener('pointerup',()=>{{menu.remove();paint();}});
                    }}
                    }})();</script>""")
                search(page, "Graph")
                assert page.locator('#search').input_value() == 'Graph'
                assert page.evaluate("document.activeElement.id === 'search'")
                search(page, "")
                assert page.locator('#search').input_value() == ''
            print(json.dumps({"search_follows_workspace_header": True}), flush=True)
            page.set_viewport_size({"width": 400, "height": 300})
            for event, delay in [("pointerup", 0), ("click", 0), ("click", 100), ("click", 1000)]:
                page.set_content('<button style="position:absolute;left:20px;top:20px;'
                    'width:60px;height:32px">Target</button>'
                    '<script id="paint-evidence" type="application/json"></script>')
                page.evaluate("({entry, event, delay}) => {"
                    "window.clickPaintCompleted = false;"
                    "const evidence = document.getElementById('paint-evidence');"
                    "evidence.textContent = JSON.stringify([entry]);"
                    "document.querySelector('button').onmousedown = () => {"
                    "evidence.textContent = JSON.stringify([entry]); };"
                    "document.querySelector('button').addEventListener(event, () => {"
                    "const paint = () => { window.clickPaintCompleted = true;"
                    "evidence.textContent = JSON.stringify([entry]); };"
                    "if (delay) setTimeout(paint, delay); else paint(); }); }",
                    {"entry": entry, "event": event, "delay": delay})
                click(page, "Target")
                assert page.evaluate("window.clickPaintCompleted === true")
                assert page.evaluate("!('__review_paint' in window)")
                print(json.dumps({"event": event, "delay_ms": delay, "passed": True}), flush=True)
        finally:
            browser.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--chromium", required=True)
    run(parser.parse_args().chromium)
