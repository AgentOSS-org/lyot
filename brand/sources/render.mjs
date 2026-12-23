// Render the original PNGs from the checked-in SVGs.
import {chromium} from '../../web/node_modules/playwright/index.mjs'
import {readFile} from 'node:fs/promises'
import {fileURLToPath} from 'node:url'
import {resolve} from 'node:path'
const brand=fileURLToPath(new URL('..',import.meta.url))
const browser=await chromium.launch()
try {
  const page=await browser.newPage()
  for (const [name,width,height] of [
    ...[16,20,24,32,180,512].map(n=>['mark',n,n]),
    ['mark.reverse',512,512],['logo',864,288],['logo.reverse',864,288],['avatar',800,800]
  ]){
    const avatar=name==='avatar'
    const svg=await readFile(resolve(brand,(avatar?'mark':name)+'.svg'),'utf8')
    await page.setViewportSize({width,height})
    await page.setContent('<style>body{margin:0;display:grid;place-items:center;height:100vh;background:'+(avatar?'#103b32':'transparent')+'}svg{display:block;width:'+(avatar?'84%':'100%')+'}</style>'+svg)
    await page.screenshot({path:resolve(brand,'png',name+'-'+width+'.png'),omitBackground:true})
  }
} finally {await browser.close()}
