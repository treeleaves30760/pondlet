// The documentation site: the Markdown in docs/ as it is, served at
// https://treeleaves30760.github.io/pondlet/. The files stay readable on GitHub
// where they are; everything the site needs on top of them is done here, at
// build time:
//
// - docs/README.md is the home page (a rewrite to index.md); docs/design/ is
//   the design record and is left out of the site and the sitemap;
// - a relative link that leaves docs/ (examples/, layouts/, source files) goes
//   to the file on GitHub, and the build fails if that file does not exist;
//   links between pages are checked by VitePress (no ignoreDeadLinks), and
//   check.mjs checks every link and anchor of the built site;
// - headings get GitHub's anchors, so a `page.md#heading` link written for
//   GitHub works here too;
// - every page gets its description (its first paragraph unless its front
//   matter says otherwise), a canonical URL, Open Graph and Twitter tags and
//   JSON-LD; the 404 page is noindex.
import { existsSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { defineConfig, type HeadConfig } from 'vitepress'

const HOST = 'https://treeleaves30760.github.io'
const BASE = '/pondlet/'
const SITE = HOST + BASE
const REPO = 'https://github.com/treeleaves30760/pondlet'
const WEBSITE = 'https://pondlet.treeleaves30760.com'
const SITE_NAME = 'pondlet documentation'
const SITE_DESCRIPTION =
  'How to use pondlet: a committed team file that runs the coding-agent CLIs you already use - ' +
  'Claude Code, Codex, OpenCode and others - as a team with a top agent, channels, wires and workflows.'
const OG_IMAGE = { url: `${SITE}og.png`, width: '1200', height: '630', alt: 'pondlet documentation' }

const docsDir = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const repoDir = resolve(docsDir, '..')
const designDir = join(docsDir, 'design')

/**
 * GitHub's anchor for a heading, as `crates/pondlet/tests/docs.rs` computes it
 * (the test holds every `page.md#anchor` in the documents to it): lower case,
 * punctuation but `-` and `_` dropped, each space made `-`. markdown-it-anchor
 * adds `-1`, `-2` to a repeated one, as GitHub does.
 */
function githubSlug(heading: string): string {
  let out = ''
  for (const c of heading.toLowerCase()) {
    if (c === ' ') out += '-'
    else if (c === '-' || c === '_' || /[\p{L}\p{N}]/u.test(c)) out += c
  }
  return out
}

/** The page's URL from its (rewritten) path: `index.md` is the root, `cli.md` is `cli`. */
function pageUrl(relativePath: string): string {
  return SITE + relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '')
}

/** A page's first paragraph after its heading, as plain text. */
function firstParagraph(source: string): string {
  const body = source.replace(/^---\n[\s\S]*?\n---\n/, '')
  const lines = body.split('\n')
  const paragraph: string[] = []
  for (const line of lines) {
    if (line.startsWith('#')) {
      if (paragraph.length) break
      continue
    }
    if (line.trim() === '') {
      if (paragraph.length) break
      continue
    }
    if (line.startsWith('```') || line.startsWith('|')) break
    paragraph.push(line.trim())
  }
  return paragraph
    .join(' ')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\*\*([^*]*)\*\*/g, '$1')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/\s+/g, ' ')
    .trim()
}

/** At most `max` characters: whole sentences if they fit, else whole words and an ellipsis. */
function clip(text: string, max = 160): string {
  if (text.length <= max) return text
  // A sentence ends at . ! or ? before a space: `protocol.rs` and `concepts.md` end none.
  const sentences = text.match(/.*?[.!?](\s+|$)/g) ?? []
  let out = ''
  for (const sentence of sentences) {
    if ((out + sentence).trim().length > max) break
    out += sentence
  }
  if (out.trim().length >= 60) return out.trim()
  return text.slice(0, max - 1).replace(/\s+\S*$/, '') + '…'
}

/** JSON for a <script> element: `<` escaped so no text in it can end the element. */
function jsonLd(data: unknown): HeadConfig {
  return ['script', { type: 'application/ld+json' }, JSON.stringify(data).replace(/</g, '\\u003c')]
}

/** The sidebar, in reading order; previous and next follow it. */
const sidebar = [
  {
    text: 'Start',
    items: [
      { text: 'Overview', link: '/' },
      { text: 'Getting started', link: '/getting-started' },
      { text: 'Concepts', link: '/concepts' },
    ],
  },
  {
    text: 'Run a team',
    items: [
      { text: 'The team file', link: '/team-file' },
      { text: 'The top agent', link: '/top-agent' },
      { text: 'The command line', link: '/cli' },
      { text: 'The terminal UI', link: '/tui' },
      { text: 'The page', link: '/page' },
    ],
  },
  {
    text: 'Make it yours',
    items: [
      { text: 'Layouts', link: '/layouts' },
      { text: 'Mods', link: '/mods' },
      { text: 'State sources', link: '/state-sources' },
    ],
  },
  {
    text: 'Further',
    items: [
      { text: 'Graduating to KohakuTerrarium', link: '/graduate' },
      { text: 'Security', link: '/security' },
      { text: 'Troubleshooting', link: '/troubleshooting' },
      { text: 'The IPC protocol', link: '/ipc' },
    ],
  },
]

/** A sidebar entry's name for a page, for its breadcrumb. */
const sidebarName = new Map<string, string>(
  sidebar.flatMap((group) => group.items.map((item) => [item.link, item.text] as [string, string])),
)

export default defineConfig({
  lang: 'en',
  title: SITE_NAME,
  titleTemplate: ':title | pondlet docs',
  description: SITE_DESCRIPTION,
  base: BASE,
  cleanUrls: true,
  lastUpdated: true,
  srcExclude: ['design/**', 'node_modules/**'],
  rewrites: { 'README.md': 'index.md' },
  // Not set on purpose: ignoreDeadLinks. A link to a page that does not exist fails the build.

  sitemap: { hostname: SITE },

  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: `${BASE}favicon.svg` }],
    // The text face is fetched with the page, not after the first layout: no shift when it lands.
    [
      'link',
      { rel: 'preload', href: `${BASE}fonts/recursive.woff2`, as: 'font', type: 'font/woff2', crossorigin: '' },
    ],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: light)', content: '#f1f3ee' }],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: dark)', content: '#0a1918' }],
  ],

  markdown: {
    anchor: { slugify: githubSlug },
    config(md) {
      // Vue reads `{{ }}` in text as an interpolation; the documents show it inside inline code
      // (a `--format` template, KohakuTerrarium's Jinja). Code is shown as written.
      const codeInline = md.renderer.rules.code_inline!
      md.renderer.rules.code_inline = (tokens, idx, options, env, self) => {
        tokens[idx].attrSet('v-pre', '')
        return codeInline(tokens, idx, options, env, self)
      }

      // A relative link that leaves the site's pages goes to the file on GitHub.
      md.core.ruler.push('pondlet_links', (state) => {
        const file: string | undefined = state.env?.path
        if (!file) return
        for (const block of state.tokens) {
          for (const token of block.children ?? []) {
            if (token.type !== 'link_open') continue
            const href = token.attrGet('href')
            if (!href || /^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith('#') || href.startsWith('/')) continue
            const hash = href.indexOf('#')
            const target = hash >= 0 ? href.slice(0, hash) : href
            const anchor = hash >= 0 ? href.slice(hash) : ''
            const absolute = resolve(dirname(file), decodeURIComponent(target))
            const inside = absolute.startsWith(docsDir + sep) && !absolute.startsWith(designDir + sep)
            if (inside && absolute.endsWith('.md')) {
              // A page of the site: VitePress resolves it and fails the build if it is missing.
              // The home page is README.md on GitHub and index.md here.
              if (absolute === join(docsDir, 'README.md')) token.attrSet('href', `./index.md${anchor}`)
              continue
            }
            if (!existsSync(absolute)) {
              throw new Error(`${relative(repoDir, file).split(sep).join("/")}: the link (${href}) points at nothing`)
            }
            const path = relative(repoDir, absolute).split(sep).join('/')
            const kind = statSync(absolute).isDirectory() ? 'tree' : 'blob'
            token.attrSet('href', `${REPO}/${kind}/main/${path}${anchor}`)
          }
        }
      })
    },
  },

  transformPageData(pageData) {
    if (pageData.isNotFound) return
    if (!pageData.frontmatter.description) {
      const source = readFileSync(join(docsDir, pageData.filePath), 'utf8').replace(/\r\n/g, '\n')
      pageData.description = clip(firstParagraph(source))
    }
    if (pageData.relativePath === 'index.md') {
      // The home page's heading is the site's name; "pondlet documentation | pondlet docs" says it twice.
      pageData.titleTemplate = false
    }
  },

  transformHead({ pageData, title, description }) {
    if (pageData.isNotFound || pageData.relativePath === '404.md') {
      return [['meta', { name: 'robots', content: 'noindex' }]]
    }
    const url = pageUrl(pageData.relativePath)
    const home = pageData.relativePath === 'index.md'
    const head: HeadConfig[] = [
      ['link', { rel: 'canonical', href: url }],
      ['meta', { property: 'og:type', content: home ? 'website' : 'article' }],
      ['meta', { property: 'og:site_name', content: SITE_NAME }],
      ['meta', { property: 'og:url', content: url }],
      ['meta', { property: 'og:title', content: title }],
      ['meta', { property: 'og:description', content: description }],
      ['meta', { property: 'og:image', content: OG_IMAGE.url }],
      ['meta', { property: 'og:image:type', content: 'image/png' }],
      ['meta', { property: 'og:image:width', content: OG_IMAGE.width }],
      ['meta', { property: 'og:image:height', content: OG_IMAGE.height }],
      ['meta', { property: 'og:image:alt', content: OG_IMAGE.alt }],
      ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
      ['meta', { name: 'twitter:title', content: title }],
      ['meta', { name: 'twitter:description', content: description }],
      ['meta', { name: 'twitter:image', content: OG_IMAGE.url }],
      ['meta', { name: 'twitter:image:alt', content: OG_IMAGE.alt }],
    ]
    const modified = pageData.lastUpdated ? new Date(pageData.lastUpdated).toISOString() : undefined
    const website = {
      '@type': 'WebSite',
      '@id': `${SITE}#website`,
      name: SITE_NAME,
      url: SITE,
      description: SITE_DESCRIPTION,
      inLanguage: 'en',
    }
    const software = {
      '@type': 'SoftwareSourceCode',
      name: 'pondlet',
      codeRepository: REPO,
      programmingLanguage: 'Rust',
      license: `${REPO}/blob/main/LICENSE`,
      url: WEBSITE,
    }
    if (home) {
      head.push(jsonLd({ '@context': 'https://schema.org', ...website, about: software }))
    } else {
      const route = '/' + pageData.relativePath.replace(/\.md$/, '')
      head.push(
        jsonLd({
          '@context': 'https://schema.org',
          // The protocol page documents a programming interface; the others are technical articles.
          '@type': pageData.relativePath === 'ipc.md' ? 'APIReference' : 'TechArticle',
          headline: pageData.title,
          description,
          url,
          mainEntityOfPage: url,
          inLanguage: 'en',
          ...(modified ? { dateModified: modified } : {}),
          image: OG_IMAGE.url,
          isPartOf: { '@id': `${SITE}#website`, ...website },
          about: software,
        }),
        jsonLd({
          '@context': 'https://schema.org',
          '@type': 'BreadcrumbList',
          itemListElement: [
            { '@type': 'ListItem', position: 1, name: 'Documentation', item: SITE },
            { '@type': 'ListItem', position: 2, name: sidebarName.get(route) ?? pageData.title, item: url },
          ],
        }),
      )
    }
    return head
  },

  themeConfig: {
    siteTitle: 'pondlet',
    logo: { src: '/favicon.svg', alt: '' },
    nav: [
      // Lit on every page of the documentation, and not on the 404 page.
      {
        text: 'Documentation',
        link: '/',
        activeMatch: `^/(${[...sidebarName.keys()].map((link) => link.slice(1)).join('|')})$`,
      },
      { text: 'Website', link: WEBSITE },
    ],
    socialLinks: [{ icon: 'github', link: REPO, ariaLabel: 'pondlet on GitHub' }],
    sidebar,
    outline: { level: [2, 3], label: 'On this page' },
    editLink: { pattern: `${REPO}/edit/main/docs/:path`, text: 'Edit this page on GitHub' },
    lastUpdated: { text: 'Last changed', formatOptions: { dateStyle: 'medium', forceLocale: true } },
    search: { provider: 'local' },
    externalLinkIcon: true,
    footer: {
      message:
        'pondlet is pre-alpha: built from source, no release yet. MIT licence. ' +
        `<a href="${WEBSITE}">Website</a> · <a href="${REPO}">Source on GitHub</a>`,
    },
    notFound: {
      title: 'This page is not here',
      quote: 'The link may be old, or the page may have moved. The documentation starts from its home page.',
      linkLabel: 'Go to the documentation home',
      linkText: 'Documentation home',
    },
  },
})
