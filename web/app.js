'use strict'
const $ = id => document.getElementById(id)
const labels = {
  normal:'参考正常', suspect:'疑似降智', other:'其他数值', missing:'未返回 top_p', conflict:'不同事件数值冲突',
  invalid:'数值无效', modified:'中间件已改写', disabled:'已停用', credential:'凭据未就绪', quota:'额度触顶',
  unavailable:'暂无可用账号', busy:'并发或额度不足', denied:'请求被拒绝', limited:'触发限流', auth:'认证失败',
  unsupported:'模型或请求不支持', timeout:'请求超时', incomplete:'响应未完成', upstream:'上游异常', error:'检测失败',
  enabled:'已启用', removed:'已移除', none:'未检测', active:'检测中', queued:'排队中', local:'请求失败'
}
const group = s => {
  if (['normal','suspect','none'].includes(s)) return s
  if (['disabled','credential','quota','unavailable','busy'].includes(s)) return 'skipped'
  if (['other','missing','invalid','conflict','modified'].includes(s)) return 'unknown'
  if (['queued','active'].includes(s)) return 'active'
  return 'error'
}
let accounts = [], records = [], visible = [], historyMode = false, sort = 0, busy = false, cancel = false, loading = false
const selected = new Set(), pending = new Map(), index = new Map()
const esc = v => String(v ?? '—').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]))
const fmt = t => t ? new Date(t).toLocaleString('zh-CN',{hour12:false}) : '—'
const number = p => p == null ? '—' : p === 1 ? '1.00' : String(p)
const options = a => a.map(v=>'<option value="'+esc(v)+'">'+esc(v)+'</option>').join('')
function notice(message='') {
  $('notice').textContent = message
  $('notice').hidden = !message
}
async function api(path,data) {
  const bridge=window.codexProxyPlugin
  if (!bridge || bridge.version!==2) throw new Error('请从 CPRS 插件管理页面打开此工具。')
  const req = data ? {method:'POST',path,contentType:'application/json',body:JSON.stringify(data)} : {method:'GET',path}
  const reply = await bridge.request(req)
  const body = JSON.parse(new TextDecoder().decode(reply.body))
  if (reply.status!==200) throw new Error(body.message || 'HTTP '+reply.status)
  return body
}
function accountRows() {
  const latest = new Map()
  for (const r of records) if (r.model===$('model').value && !latest.has(r.id)) latest.set(r.id,r)
  return accounts.map(a=>({a,r:latest.get(a.id),s:pending.get(a.id)||latest.get(a.id)?.status||'none'}))
}
function filtered(rows) {
  const needle=$('search').value.trim().toLowerCase()
  return rows.filter(({a,s})=>(!$('plan').value || a.plan===$('plan').value) &&
    (!$('filter').value || group(s)===$('filter').value) && (a.name+' '+a.id).toLowerCase().includes(needle))
}
function buttons() {
  const locked=busy||loading
  for(const id of ['refresh','plan','model','limit','latest','history','export']) $(id).disabled=locked
  $('all').disabled=locked || !accounts.some(a=>a.state==='enabled')
  $('selected').textContent=selected.size?'检测选中 ('+selected.size+')':'检测选中'
  $('selected').disabled=locked||!selected.size
  $('retry').disabled=locked||!accountRows().some(({a,s})=>a.state==='enabled'&&s==='suspect')
  $('stop').hidden=!busy
  $('stop').disabled=cancel
  $('selected').hidden=$('all').hidden=$('retry').hidden=busy||historyMode
  const ids=visible.filter(x=>x.a.state==='enabled').map(x=>x.a.id)
  $('toggle').hidden=historyMode
  $('toggle').disabled=locked||!ids.length
  $('toggle').checked=!!ids.length&&ids.every(id=>selected.has(id))
  $('toggle').indeterminate=!$('toggle').checked&&ids.some(id=>selected.has(id))
}
function render() {
  const rows=accountRows()
  const metrics=[['账号总数','',rows.length],['参考正常','normal'],['疑似降智','suspect'],['未能判断','unknown'],['未检测','none']]
  $('stats').innerHTML=metrics.map(([label,k,n])=>{
    const count=n??rows.filter(({s})=>k==='unknown'?['unknown','skipped','error'].includes(group(s)):group(s)===k).length
    return '<div class="metric">'+label+'<strong class="'+k+'">'+count+'</strong></div>'
  }).join('')
  const source=historyMode?records.filter(r=>r.model===$('model').value).map(r=>({r,s:r.status,a:index.get(r.id)||{id:r.id,name:r.id,state:'removed'}})):rows
  visible=filtered(source)
  if(sort) visible.sort((x,y)=>x.r?.topP==null?(y.r?.topP==null?0:1):y.r?.topP==null?-1:sort*(x.r.topP-y.r.topP))
  $('sort').textContent='top_p '+(sort===1?'↑':sort===-1?'↓':'↕')
  $('rows').innerHTML=visible.map(({a,r,s},i)=>{
    const running=pending.has(a.id)&&!historyMode
    if(running) r=null
    const off=a.state!=='enabled'||busy||loading?' disabled':''
    const detail=[r?.source,r?.http?'HTTP '+r.http:'',r?.returnedModel].filter(Boolean).join(' · ')
    return '<tr><td>'+(historyMode?'':'<input aria-label="选中 '+esc(a.name)+'" type="checkbox" data-select="'+i+'"'+off+(selected.has(a.id)?' checked':'')+'>')+'</td>'+
      '<td><b title="'+esc(a.name||a.id)+'">'+esc(a.name||a.id)+'</b><div class="secondary">'+esc(a.plan||'未知套餐')+' · '+esc(a.id.slice(-6))+'</div></td>'+
      '<td>'+esc(labels[a.state]||'未知')+'</td><td class="val">'+number(r?.topP)+'</td>'+
      '<td><span class="badge '+group(s)+'">'+esc(labels[s]||s)+'</span>'+(detail?'<div class="secondary">'+esc(detail)+'</div>':'')+'</td>'+
      '<td>'+(r?(r.elapsedMs/1000).toFixed(2)+' s':'—')+'</td><td>'+fmt(r?.time)+'</td>'+
      '<td><button data-check="'+i+'"'+off+'>'+(r?'复测':'检测')+'</button></td></tr>'
  }).join('') || '<tr><td colspan="8" class="empty">'+(loading?'正在读取账号…':historyMode?'暂无符合条件的检测记录':'暂无符合条件的账号')+'</td></tr>'
  $('count').textContent='显示 '+visible.length+' / '+source.length+(historyMode?' 条记录 · 最近 300 条内':' 个账号')
  buttons()
}
async function refresh() {
  if(loading||busy)return
  loading=true; notice();render()
  try {
    const data=await api('api/status')
    const model=$('model').value
    $('model').innerHTML=options(data.models)
    if(data.models.includes(model))$('model').value=model
    accounts=data.accounts;records=data.records
    index.clear()
    for (const a of accounts)index.set(a.id,a)
    for (const id of selected)if(index.get(id)?.state!=='enabled')selected.delete(id)
    $('plan').innerHTML='<option value="">全部套餐</option>'+options([...new Set(accounts.map(a=>a.plan).filter(Boolean))])
    $('hint').textContent='top_p 参考正常值 '+number(data.normal)+' · 疑似异常值 '+number(data.suspect)+' · 账号已启用仍可能受额度限制'
  }catch(e){notice(e.message)}
  finally{loading=false;render()}
}
async function run(list) {
  if(busy||loading)return
  const tasks=[...new Set(list)].filter(id=>index.get(id)?.state==='enabled')
  if(!tasks.length)return
  const model=$('model').value
  let cursor=0,done=0,failures=0
  busy=true; cancel=false;notice()
  $('run').hidden=false;$('csvPanel').hidden=true
  $('bar').max=tasks.length
  tasks.forEach(id=>pending.set(id,'queued'))
  function progress(){
    $('bar').value=done
    $('summary').textContent=(cancel?'已停止排队':busy?'检测进度':'本次结束')+' · '+done+' / '+tasks.length+(failures?' · 请求失败 '+failures:'')
    render()
  }
  async function worker(){
    while(!cancel&&cursor<tasks.length){
      const id=tasks[cursor++]
      pending.set(id,'active');progress()
      try{
        const {record,saved}=await api('api/check',{id,model})
        records.unshift(record)
        if(!saved)notice('有检测结果未能持久保存，请先导出。')
      }catch(e){
        failures++;notice('请求失败，'+e.message)
        records.unshift({id,model,time:Date.now(),status:'local',elapsedMs:0})
      }finally{
        pending.delete(id);done++;progress()
      }
    }
  }
  try{await Promise.all(Array.from({length:Number($('limit').value)},worker))}
  finally{busy=false;pending.clear();records.length=Math.min(records.length,300);progress()}
}
$('refresh').onclick=refresh
$('all').onclick=()=>run(accounts.map(a=>a.id))
$('selected').onclick=()=>run([...selected])
$('retry').onclick=()=>run(accountRows().filter(x=>x.s==='suspect').map(x=>x.a.id))
$('stop').onclick=()=>{cancel=true;for(const [id,s] of pending)if(s==='queued')pending.delete(id);$('summary').textContent='已停止排队，等待已发请求结束';render()}
$('toggle').onchange=e=>{for(const {a} of visible)if(a.state==='enabled')e.target.checked?selected.add(a.id):selected.delete(a.id);render()}
$('rows').onchange=e=>{const a=visible[e.target.dataset.select]?.a;if(a){e.target.checked?selected.add(a.id):selected.delete(a.id);buttons()}}
$('rows').onclick=e=>{const a=visible[e.target.dataset.check]?.a;if(a)run([a.id])}
$('sort').onclick=()=>{sort=sort===0?1:sort===1?-1:0;render()}
for(const id of ['model','plan','filter','search']) $(id).oninput=()=>{$('csvPanel').hidden=true;render()}
for(const id of ['latest','history'])$(id).onclick=()=>{
  historyMode=id==='history'
  for(const tab of ['latest','history'])$(tab).setAttribute('aria-pressed',String(id===tab))
  $('filter').value='';$('csvPanel').hidden=true;sort=0;render()
}
function csvCell(v){
  let s=String(v??'')
  if(/^[\s]*[=+@-]/.test(s))s="'"+s
  return '"'+s.replace(/"/g,'""')+'"'
}
$('export').onclick=()=>{
  const data=[['账号','套餐','当前状态','请求模型','返回模型','top_p','判定','来源事件','HTTP','耗时(ms)','检测时间'],
    ...visible.map(({a,r,s})=>[a.name||a.id,a.plan,labels[a.state],$('model').value,r?.returnedModel,r?.topP,labels[s],r?.source,r?.http,r?.elapsedMs,fmt(r?.time)])]
  $('csv').value=data.map(row=>row.map(csvCell).join(',')).join('\r\n')
  $('csvPanel').hidden=false
  $('csvPanel').scrollIntoView({block:'nearest'})
}
$('copy').onclick=()=>{
  $('csv').focus();$('csv').select()
  let ok=false
  try{ok=document.execCommand('copy')}catch{}
  $('csvHint').textContent=ok?'已复制，请妥善保管账号信息。':'已选中 CSV，请按 Ctrl+C 复制。'
}
$('download').onclick=()=>{
  const url=URL.createObjectURL(new Blob(['\uFEFF',$('csv').value],{type:'text/csv;charset=utf-8'}))
  const a=document.createElement('a');a.href=url;a.download='astra-top-p-'+Date.now()+'.csv';a.click()
  setTimeout(()=>URL.revokeObjectURL(url),10000)
}
$('close').onclick=()=>{$('csvPanel').hidden=true;$('csv').value=''}
refresh()
