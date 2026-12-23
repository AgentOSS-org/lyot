// Verify the distributed kit with Node alone. Only --write needs Chromium and gs.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'

const root = new URL('../', import.meta.url)
const read = file => readFileSync(new URL(file, root))
const write = (file, data) => writeFileSync(new URL(file, root), data)
const digest = data => createHash('sha256').update(data).digest('hex')
const sizes = [16, 20, 24, 32, 180, 512]
const masters = JSON.parse(read('sources/inventory.json'))
for (const [file, hash] of Object.entries(masters.sha256)) {
  assert.equal(digest(read(file)), hash, file)
}

// Cut the L and circular light out of the plate. Keep the lettering separate.
function oneInk(name, color) {
  const mark = read('mark.svg').toString().split('aria-label="Lyot">')[1].split('</svg>')[0]
  const holes = [...mark.matchAll(/<path d="([^"]+)"/g)].map(m => m[1])
  assert.equal(holes.length, 2)
  assert.ok(mark.includes('<rect width="48" height="48" rx="12"'))
  const plate = 'M12 0H36A12 12 0 0 1 48 12V36A12 12 0 0 1 36 48H12A12 12 0 0 1 0 36V12A12 12 0 0 1 12 0Z'
  const path = '<path fill-rule="evenodd" d="' + plate + holes.join('') + '"/>'
  const svg = read(name + '.svg').toString()
  assert.ok(svg.includes(mark))
  return svg.replace(mark, '\n' + path + '\n')
    .replace('fill="none"', 'fill="' + color + '"').replace(' fill="#103b32"', '')
}

async function render() {
  const {chromium} = await import('../../web/node_modules/playwright/index.mjs')
  mkdirSync(new URL('mono/', root), {recursive:true})
  const browser = await chromium.launch()
  try {
    const page = await browser.newPage()
    async function place(svg, width, height) {
      await page.setViewportSize({width, height})
      await page.setContent('<style>@page{size:' + width + 'px ' + height +
        'px;margin:0}body{margin:0}svg{display:block;width:100%}</style>' + svg)
    }
    for (const size of sizes.filter(n => n < 512)) {
      await place(read('mark.reverse.svg'), size, size)
      write('png/mark.reverse-' + size + '.png', await page.screenshot({omitBackground:true}))
    }
    for (const name of ['mark', 'logo']) {
      for (const [ink, color] of [['black','#000000'], ['white','#ffffff']]) {
        const file = 'mono/' + name + '.' + ink
        const svg = oneInk(name, color)
        write(file + '.svg', svg)
        const [width, height] = name === 'mark' ? [512,512] : [864,288]
        await place(svg, width, height)
        write(file + '-' + width + '.png', await page.screenshot({omitBackground:true}))
        if (ink === 'black') {
          await place(svg, ...(name === 'mark' ? [192,192] : [432,144]))
          const input = await page.pdf({preferCSSPageSize:true})
          // Normalize timestamps so repeated local builds produce the same digest.
          write(file + '.pdf', execFileSync('gs', [
            '-q','-dBATCH','-dNOPAUSE','-sDEVICE=pdfwrite','-sColorConversionStrategy=Gray',
            '-sOutputFile=-','-'
          ], {input, env:{...process.env, TZ:'UTC', SOURCE_DATE_EPOCH:'0'}}))
        }
      }
    }
  } finally {
    await browser.close()
  }
}

const rebuild = process.argv[2] === '--write'
assert.ok(process.argv.length === 2 || (rebuild && process.argv.length === 3), 'Usage: node exports.mjs [--write]')
if (rebuild) await render()

const inventory = {}
function record(file, width, height) {
  const data = read(file)
  let unit
  if (file.endsWith('.png')) {
    unit = 'px'
    assert.equal(data.subarray(1,4).toString(), 'PNG', file)
    assert.equal(data.readUInt32BE(16), width, file)
    assert.equal(data.readUInt32BE(20), height, file)
    const alpha = !file.includes('avatar')
    assert.equal(data[25], alpha ? 6 : 2, file)
  } else if (file.endsWith('.pdf')) {
    unit = 'pt'
    const box = data.toString('latin1').match(/\/MediaBox\s*\[([^\]]+)\]/)
    assert.deepEqual(box?.[1].trim().split(/\s+/).map(Number), [0,0,width,height], file)
  } else {
    unit = 'viewBox'
    assert.ok(data.includes('viewBox="0 0 ' + width + ' ' + height + '"'), file)
    assert.ok(data.includes('aria-label="Lyot"'), file)
  }
  inventory[file] = {width, height, unit, sha256:digest(data)}
}
for (const suffix of ['', '.reverse']) {
  record('logo' + suffix + '.svg', 108, 36)
  record('mark' + suffix + '.svg', 48, 48)
  record('png/logo' + suffix + '-864.png', 864, 288)
  for (const n of sizes) record('png/mark' + suffix + '-' + n + '.png', n, n)
}
record('png/avatar-800.png', 800, 800)
for (const ink of ['black', 'white']) {
  record('mono/logo.' + ink + '.svg', 108, 36)
  record('mono/mark.' + ink + '.svg', 48, 48)
  record('mono/logo.' + ink + '-864.png', 864, 288)
  record('mono/mark.' + ink + '-512.png', 512, 512)
}
record('mono/logo.black.pdf', 324, 108)
record('mono/mark.black.pdf', 144, 144)
const files = readdirSync(fileURLToPath(root), {recursive:true})
  .map(file => file.replaceAll('\\', '/'))
  .filter(file => !file.startsWith('sources/') && /\.(png|svg|pdf)$/.test(file))
assert.deepEqual(files.sort(), Object.keys(inventory).sort())
if (rebuild) write('exports.json', JSON.stringify(inventory, null, 2) + '\n')
assert.deepEqual(inventory, JSON.parse(read('exports.json')))
console.log('Verified the source inventory and ' + files.length + ' Lyot exports.')
