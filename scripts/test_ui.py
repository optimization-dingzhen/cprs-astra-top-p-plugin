"""Exercise the management page offline against a synthetic CPRS bridge."""
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
MOCK = """
window.mockCalls = []
let active = 0
window.peak = 0
window.codexProxyPlugin={version:2,request:async req=>{
  const accounts=Array.from({length:11},(_,i)=>({name:'user'+(i+1)+'@example.org',id:'account-'+i,plan:i%2?'Team':'Plus',state:i===10?'disabled':'enabled'}))
  const models=['gpt-6.3-astra','gpt-6.2-astra']
  const records=accounts.slice(0,5).map((a,i)=>({id:a.id,model:models[0],status:['normal','suspect','missing','limited','other'][i],time:Date.now(),topP:[1,0.98,null,null,0.92][i],elapsedMs:1430,source:i<2?'response.created':null,returnedModel:i<2?models[0]:null}))
  let data={accounts,records,models,normal:1,suspect:0.98}
  if(req.method==='POST'){
    const input=JSON.parse(req.body)
    window.mockCalls.push(input)
    active++;window.peak=Math.max(active,window.peak)
    await new Promise(resolve=>setTimeout(resolve,180))
    active--
    data={record:{...input,topP:1,status:'normal',source:'response.created',elapsedMs:1240,time:Date.now()},saved:true}
  }
  return {status:200,body:new TextEncoder().encode(JSON.stringify(data))}
}}
"""

def test_ui():
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        page = browser.new_page(viewport={"width":1120,"height":820})
        errors = []
        page.on("pageerror",lambda e: errors.append(str(e)))
        page.add_init_script(MOCK)
        page.goto((ROOT/"web/index.html").as_uri())
        page.wait_for_selector("#rows tr:nth-child(11)")
        assert page.locator("#rows .suspect").count()==1
        assert not page.evaluate("window.mockCalls.length")
        page.locator("#retry").click()
        page.wait_for_selector("#stop",state="hidden")
        assert page.evaluate("window.mockCalls.map(x=>x.id)")==["account-1"]
        page.locator("#plan").select_option("Team")
        page.locator("#toggle").check()
        page.locator("#limit").select_option("3")
        page.locator("#selected").click()
        page.wait_for_selector("#stop",state="hidden")
        assert page.evaluate("window.mockCalls.length")==6
        assert page.evaluate("window.peak")==3
        page.locator("#plan").select_option("")
        page.locator("#model").select_option("gpt-6.2-astra")
        page.locator("#limit").select_option("1")
        page.locator("#all").click()
        page.locator("#stop").click()
        page.wait_for_selector("#stop",state="hidden")
        assert page.evaluate("window.mockCalls.length")==7
        page.locator("#history").click()
        assert page.locator("#rows tr").count()==1
        page.locator("#export").click()
        assert "gpt-6.2-astra" in page.locator("#csv").input_value()
        assert page.evaluate("csvCell('=1+1')").startswith("\"'")
        page.set_viewport_size({"width":385,"height":820})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        assert not errors, errors
        browser.close()

if __name__=="__main__":
    test_ui()
    print("UI checks passed")
