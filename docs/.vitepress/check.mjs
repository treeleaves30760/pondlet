// Checks the built site (run after `vitepress build`; exits 1 on any problem):
//
// - every link and anchor inside the site resolves: a page, a file, a heading's id;
// - nothing in it makes the browser ask another server for anything: every script, style
//   sheet, font, image, icon and frame comes from the site itself;
// - the sitemap lists every page and only pages, on the real host, each with a last-modified
//   date, and no page of the design record is built;
// - every page has one <h1>, a title, a description, a canonical URL equal to its sitemap entry,
//   Open Graph and Twitter tags, and JSON-LD that parses; the 404 page is noindex.
//
// VitePress itself fails the build on a link to a page that does not exist, and the link rule in
// config.mts on a link to a repository file that does not exist; this checks what they leave:
// anchors, and the built pages as a whole.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'

const SITE = 'https://treeleaves30760.github.io/pondlet/'
const BASE = '/pondlet/'
const dist = fileURLToPath(new URL('./dist/', import.meta.url))
const problems = []
const problem = (text) => problems.push(text)

if (!existsSync(join(dist, 'index.html'))) {
  console.error('no built site in docs/.vitepress/dist: run `npm run build` first')
  process.exit(1)
}

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) walk(path, out)
    else out.push(path)
  }
  return out
}

const files = walk(dist).map((path) => relative(dist, path).split(sep).join('/'))
// public/google4bf4b65c8109055b.html and public/BingSiteAuth.xml prove ownership of the site to
// Google Search Console and Bing Webmaster Tools; they must not be removed. The first is not a
// page: it is left out of the page checks and must not be in the sitemap.
const OWNERSHIP = ['google4bf4b65c8109055b.html', 'BingSiteAuth.xml']
const pages = files.filter((file) => file.endsWith('.html') && !OWNERSHIP.includes(file))
const read = (file) => readFileSync(join(dist, file), 'utf8')
const decode = (text) =>
  text
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&')

/** The built file a site path is served from (clean URLs: `/pondlet/cli` is `cli.html`). */
function servedFile(pathname) {
  if (!pathname.startsWith(BASE)) return null
  const rest = decodeURIComponent(pathname.slice(BASE.length))
  for (const candidate of [rest, `${rest}.html`, `${rest}index.html`, `${rest}/index.html`]) {
    if (candidate !== '' && files.includes(candidate)) return candidate
  }
  return rest === '' && files.includes('index.html') ? 'index.html' : null
}

/** Every value of an attribute on the tags of a kind. */
function attributes(html, tag, attribute) {
  const out = []
  const tags = html.matchAll(new RegExp(`<${tag}\\b(?:[^>"]|"[^"]*")*>`, 'gi'))
  for (const [element] of tags) {
    const value = element.match(new RegExp(`\\s${attribute}="([^"]*)"`, 'i'))
    if (value) out.push({ element, value: decode(value[1]) })
  }
  return out
}

const ids = new Map(pages.map((page) => [page, new Set([...read(page).matchAll(/\sid="([^"]*)"/g)].map((m) => decode(m[1])))]))

// ---------------------------------------------------------------- links and anchors
let internal = 0
for (const page of pages) {
  const html = read(page)
  const here = new URL(page, `https://site${BASE}`)
  for (const { value: href } of attributes(html, 'a', 'href')) {
    if (/^(mailto|javascript):/i.test(href)) continue
    const url = new URL(href, here)
    if (url.host !== 'site') continue
    internal += 1
    const target = url.pathname === here.pathname && href.startsWith('#') ? page : servedFile(url.pathname)
    if (!target) {
      problem(`${page}: the link ${href} goes to no page or file`)
      continue
    }
    const anchor = decodeURIComponent(url.hash.slice(1))
    if (anchor && target.endsWith('.html') && !ids.get(target)?.has(anchor)) {
      problem(`${page}: the link ${href}: ${target} has no element with id "${anchor}"`)
    }
  }
}
if (internal < 200) problem(`only ${internal} links inside the site were found; is the check reading the pages?`)

// ------------------------------------------------------ requests to other servers
const isLocal = (value, from) => {
  if (value.startsWith('data:') || value.startsWith('#')) return true
  const url = new URL(value, new URL(from, `https://site${BASE}`))
  return url.host === 'site'
}
for (const page of pages) {
  const html = read(page)
  const requests = [
    ...attributes(html, 'script', 'src'),
    ...attributes(html, 'img', 'src'),
    ...attributes(html, 'iframe', 'src'),
    ...attributes(html, 'source', 'src'),
    ...attributes(html, 'link', 'href').filter(({ element }) => !/rel="canonical"/.test(element)),
  ]
  for (const { value } of requests) {
    if (!isLocal(value, page)) problem(`${page}: asks another server for ${value}`)
  }
}
for (const sheet of files.filter((file) => file.endsWith('.css'))) {
  for (const [, raw] of read(sheet).matchAll(/(?:url\(|@import\s+)\s*['"]?([^'")\s]+)/g)) {
    if (!isLocal(raw, sheet)) problem(`${sheet}: asks another server for ${raw}`)
  }
}
for (const script of files.filter((file) => file.endsWith('.js'))) {
  // A request from script: fetch, import or a script/style/font URL on another host.
  for (const [match] of read(script).matchAll(/(?:fetch|import)\(\s*["'`]https?:\/\/[^"'`]+/g)) {
    problem(`${script}: requests ${match}`)
  }
}

// --------------------------------------------------------------------- the sitemap
const sitemap = files.includes('sitemap.xml') ? read('sitemap.xml') : ''
if (!sitemap) problem('there is no sitemap.xml')
const entries = [...sitemap.matchAll(/<url>([\s\S]*?)<\/url>/g)].map(([, body]) => ({
  loc: body.match(/<loc>([^<]*)<\/loc>/)?.[1] ?? '',
  lastmod: body.match(/<lastmod>([^<]*)<\/lastmod>/)?.[1],
}))
const listed = new Set()
for (const { loc, lastmod } of entries) {
  if (!loc.startsWith(SITE)) problem(`sitemap: ${loc} is not on ${SITE}`)
  const file = servedFile(new URL(loc).pathname)
  if (!file) problem(`sitemap: ${loc} is no page of the site`)
  else listed.add(file)
  if (!lastmod || Number.isNaN(Date.parse(lastmod))) problem(`sitemap: ${loc} has no last-modified date`)
}
const contentPages = pages.filter((page) => page !== '404.html')
for (const page of contentPages) {
  if (!listed.has(page)) problem(`sitemap: ${page} is not listed`)
}
if (listed.has('404.html')) problem('sitemap: lists the 404 page')
for (const file of OWNERSHIP) {
  if (!files.includes(file)) problem(`${file} (a search engine's proof of ownership) is missing`)
  if (listed.has(file)) problem(`sitemap: lists ${file}`)
}
if (files.some((file) => file.startsWith('design/') || /pondlet-design/.test(file))) {
  problem('a page of docs/design/ was built')
}
if (!files.includes('robots.txt') || !read('robots.txt').includes(`Sitemap: ${SITE}sitemap.xml`)) {
  problem('robots.txt is missing or does not name the sitemap')
}

// ------------------------------------------------------------- each page's head
const titles = new Map()
const descriptions = new Map()
const meta = (html, key, value) => {
  const tag = [...html.matchAll(/<meta\b(?:[^>"]|"[^"]*")*>/g)].map(([m]) => m).find((m) => m.includes(`${key}="${value}"`))
  return tag ? decode(tag.match(/content="([^"]*)"/)?.[1] ?? '') : undefined
}
for (const page of pages) {
  const html = read(page)
  const body = html.slice(html.indexOf('<body'))
  // VitePress draws its 404 page in the browser (the built body is empty until then); the
  // browser pass looks at that page's heading.
  const h1 = (body.match(/<h1\b/g) ?? []).length
  if (h1 !== 1 && page !== '404.html') problem(`${page}: has ${h1} <h1> elements`)
  const title = decode(html.match(/<title>([^<]*)<\/title>/)?.[1] ?? '')
  if (!title) problem(`${page}: has no title`)
  if (page === '404.html') {
    if (meta(html, 'name', 'robots') !== 'noindex') problem('404.html: is not noindex')
    if (/rel="canonical"/.test(html)) problem('404.html: has a canonical URL')
    continue
  }
  const description = meta(html, 'name', 'description')
  if (!description || description.length < 50) problem(`${page}: its description is missing or short: "${description}"`)
  if (description && description.length > 170) problem(`${page}: its description is ${description.length} characters`)
  for (const [seen, value, what] of [
    [titles, title, 'title'],
    [descriptions, description, 'description'],
  ]) {
    if (seen.has(value)) problem(`${page}: has the same ${what} as ${seen.get(value)}`)
    seen.set(value, page)
  }
  const canonical = html.match(/<link rel="canonical" href="([^"]*)"/)?.[1]
  const expected = entries.find(({ loc }) => servedFile(new URL(loc).pathname) === page)?.loc
  if (!canonical || canonical !== expected) problem(`${page}: canonical ${canonical} is not its sitemap entry ${expected}`)
  for (const [key, name] of [
    ['property', 'og:title'],
    ['property', 'og:description'],
    ['property', 'og:url'],
    ['property', 'og:image'],
    ['property', 'og:type'],
    ['name', 'twitter:card'],
    ['name', 'twitter:image'],
  ]) {
    if (!meta(html, key, name)) problem(`${page}: has no ${name}`)
  }
  if (meta(html, 'property', 'og:url') !== canonical) problem(`${page}: og:url is not the canonical URL`)
  const image = meta(html, 'property', 'og:image')
  if (image && !files.includes(image.replace(SITE, ''))) problem(`${page}: its social image ${image} is not in the site`)
  const blocks = [...html.matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)].map(([, json]) => json)
  if (blocks.length === 0) problem(`${page}: has no JSON-LD`)
  const types = []
  for (const json of blocks) {
    try {
      const data = JSON.parse(json)
      if (data['@context'] !== 'https://schema.org' || !data['@type']) problem(`${page}: JSON-LD without @context or @type`)
      types.push(data['@type'])
    } catch (error) {
      problem(`${page}: JSON-LD does not parse: ${error.message}`)
    }
  }
  const wanted = page === 'index.html' ? ['WebSite'] : [page === 'ipc.html' ? 'APIReference' : 'TechArticle', 'BreadcrumbList']
  for (const type of wanted) if (!types.includes(type)) problem(`${page}: has no ${type} JSON-LD`)
}

if (problems.length) {
  console.error(problems.join('\n'))
  console.error(`\n${problems.length} problem(s) in the built site`)
  process.exit(1)
}
console.log(
  `ok: ${pages.length} pages, ${internal} links inside the site and their anchors resolve, ` +
    `${entries.length} sitemap entries, no request to another server, heads complete`,
)
