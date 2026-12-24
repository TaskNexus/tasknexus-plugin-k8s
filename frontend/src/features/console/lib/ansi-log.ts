import type { CSSProperties } from 'react'

export type AnsiSegment = {
  text: string
  className?: string
  style?: CSSProperties
}

export type ParsedAnsiLine = {
  plainText: string
  segments: AnsiSegment[]
}

type AnsiState = {
  bold: boolean
  dim: boolean
  italic: boolean
  underline: boolean
  inverse: boolean
  strikethrough: boolean
  foreground?: string
  background?: string
}

const ANSI_TOKEN_PATTERN =
  /\x1b\[([0-9:;<=>?]*)([ -/]*)([@-~])|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()#%*+\-./][0-9A-Za-z]|\x1b[@-Z\\-_]/g

const CONTROL_CHAR_PATTERN = /[\x00-\x08\x0b-\x1f\x7f]/g

const ANSI_PALETTE_VARS = Array.from({ length: 16 }, (_, index) => `var(--k8s-ansi-${index})`)

function createDefaultState(): AnsiState {
  return {
    bold: false,
    dim: false,
    italic: false,
    underline: false,
    inverse: false,
    strikethrough: false,
  }
}

function clampColorChannel(value: number): number {
  if (!Number.isFinite(value)) {
    return 0
  }
  return Math.max(0, Math.min(255, Math.trunc(value)))
}

function resolveAnsi256Color(code: number): string | undefined {
  if (!Number.isFinite(code) || code < 0 || code > 255) {
    return undefined
  }
  if (code < 16) {
    return ANSI_PALETTE_VARS[code]
  }
  if (code < 232) {
    const offset = code - 16
    const redIndex = Math.floor(offset / 36)
    const greenIndex = Math.floor((offset % 36) / 6)
    const blueIndex = offset % 6
    const toChannel = (channelIndex: number) => (channelIndex === 0 ? 0 : 55 + channelIndex * 40)
    return `rgb(${toChannel(redIndex)}, ${toChannel(greenIndex)}, ${toChannel(blueIndex)})`
  }
  const gray = 8 + (code - 232) * 10
  return `rgb(${gray}, ${gray}, ${gray})`
}

function parseExtendedColor(
  codes: number[],
  startIndex: number,
): { color?: string; nextIndex: number } {
  const mode = codes[startIndex + 1]
  if (mode === 5 && startIndex + 2 < codes.length) {
    return {
      color: resolveAnsi256Color(codes[startIndex + 2]),
      nextIndex: startIndex + 2,
    }
  }
  if (mode === 2 && startIndex + 4 < codes.length) {
    const red = clampColorChannel(codes[startIndex + 2])
    const green = clampColorChannel(codes[startIndex + 3])
    const blue = clampColorChannel(codes[startIndex + 4])
    return {
      color: `rgb(${red}, ${green}, ${blue})`,
      nextIndex: startIndex + 4,
    }
  }
  return { nextIndex: startIndex }
}

function applySgrSequence(state: AnsiState, rawParams: string): void {
  const tokens = rawParams === '' ? ['0'] : rawParams.split(';')
  const codes: number[] = []
  for (const token of tokens) {
    if (token.includes(':')) {
      const subParts = token.split(':')
      const head = Number(subParts[0])
      const mode = Number(subParts[1])
      if ((head === 38 || head === 48) && mode === 5 && subParts.length >= 3) {
        codes.push(head, 5, Number(subParts[2]))
        continue
      }
      if ((head === 38 || head === 48) && mode === 2 && subParts.length >= 5) {
        const offset = subParts.length >= 6 ? 3 : 2
        codes.push(
          head,
          2,
          Number(subParts[offset]),
          Number(subParts[offset + 1]),
          Number(subParts[offset + 2]),
        )
        continue
      }
      codes.push(head)
      continue
    }
    codes.push(token === '' ? 0 : Number(token))
  }

  for (let index = 0; index < codes.length; index += 1) {
    const code = codes[index]
    if (!Number.isFinite(code)) {
      continue
    }
    if (code === 0) {
      state.bold = false
      state.dim = false
      state.italic = false
      state.underline = false
      state.inverse = false
      state.strikethrough = false
      state.foreground = undefined
      state.background = undefined
    } else if (code === 1) {
      state.bold = true
    } else if (code === 2) {
      state.dim = true
    } else if (code === 3) {
      state.italic = true
    } else if (code === 4) {
      state.underline = true
    } else if (code === 7) {
      state.inverse = true
    } else if (code === 9) {
      state.strikethrough = true
    } else if (code === 22) {
      state.bold = false
      state.dim = false
    } else if (code === 23) {
      state.italic = false
    } else if (code === 24) {
      state.underline = false
    } else if (code === 27) {
      state.inverse = false
    } else if (code === 29) {
      state.strikethrough = false
    } else if (code >= 30 && code <= 37) {
      state.foreground = ANSI_PALETTE_VARS[code - 30]
    } else if (code === 38) {
      const extended = parseExtendedColor(codes, index)
      if (extended.color) {
        state.foreground = extended.color
      }
      index = extended.nextIndex
    } else if (code === 39) {
      state.foreground = undefined
    } else if (code >= 40 && code <= 47) {
      state.background = ANSI_PALETTE_VARS[code - 40]
    } else if (code === 48) {
      const extended = parseExtendedColor(codes, index)
      if (extended.color) {
        state.background = extended.color
      }
      index = extended.nextIndex
    } else if (code === 49) {
      state.background = undefined
    } else if (code >= 90 && code <= 97) {
      state.foreground = ANSI_PALETTE_VARS[code - 90 + 8]
    } else if (code >= 100 && code <= 107) {
      state.background = ANSI_PALETTE_VARS[code - 100 + 8]
    }
  }
}

function buildSegmentAppearance(state: AnsiState): {
  className?: string
  style?: CSSProperties
  signature: string
} {
  const classes: string[] = []
  if (state.bold) classes.push('font-semibold')
  if (state.dim) classes.push('opacity-60')
  if (state.italic) classes.push('italic')
  if (state.underline && state.strikethrough) {
    classes.push('[text-decoration-line:underline_line-through]')
  } else if (state.underline) {
    classes.push('underline')
  } else if (state.strikethrough) {
    classes.push('line-through')
  }

  let color = state.foreground
  let backgroundColor = state.background
  if (state.inverse) {
    color = state.background ?? 'var(--color-components-panel-bg)'
    backgroundColor = state.foreground ?? 'var(--color-text-primary)'
  }

  const style: CSSProperties | undefined =
    color || backgroundColor
      ? {
          ...(color ? { color } : {}),
          ...(backgroundColor ? { backgroundColor } : {}),
        }
      : undefined
  const className = classes.length > 0 ? classes.join(' ') : undefined
  const signature = `${className ?? ''}|${color ?? ''}|${backgroundColor ?? ''}`
  return { className, style, signature }
}

function normalizeCarriageReturns(rawLine: string): string {
  if (!rawLine.includes('\r')) {
    return rawLine
  }
  const parts = rawLine.split('\r')
  for (let index = parts.length - 1; index >= 0; index -= 1) {
    if (parts[index].length > 0) {
      return parts[index]
    }
  }
  return ''
}

export function stripAnsi(rawText: string): string {
  const normalized = normalizeCarriageReturns(rawText)
  if (!normalized.includes('\x1b')) {
    return normalized.replace(CONTROL_CHAR_PATTERN, '')
  }
  return normalized.replace(ANSI_TOKEN_PATTERN, '').replace(CONTROL_CHAR_PATTERN, '')
}

export function parseAnsiLine(rawLine: string): ParsedAnsiLine {
  const normalized = normalizeCarriageReturns(rawLine)
  if (!normalized.includes('\x1b')) {
    const clean = normalized.replace(CONTROL_CHAR_PATTERN, '')
    return {
      plainText: clean,
      segments: clean ? [{ text: clean }] : [],
    }
  }

  const state = createDefaultState()
  const segments: AnsiSegment[] = []
  const plainChunks: string[] = []
  let lastSignature = ''
  let lastIndex = 0

  ANSI_TOKEN_PATTERN.lastIndex = 0
  let match: RegExpExecArray | null = ANSI_TOKEN_PATTERN.exec(normalized)

  const appendText = (rawChunk: string) => {
    const cleanChunk = rawChunk.replace(CONTROL_CHAR_PATTERN, '')
    if (!cleanChunk) {
      return
    }
    plainChunks.push(cleanChunk)
    const appearance = buildSegmentAppearance(state)
    const previous = segments[segments.length - 1]
    if (previous && appearance.signature === lastSignature) {
      previous.text += cleanChunk
      return
    }
    lastSignature = appearance.signature
    segments.push({
      text: cleanChunk,
      ...(appearance.className ? { className: appearance.className } : {}),
      ...(appearance.style ? { style: appearance.style } : {}),
    })
  }

  while (match !== null) {
    if (match.index > lastIndex) {
      appendText(normalized.slice(lastIndex, match.index))
    }
    const csiParams = match[1]
    const csiIntermediate = match[2]
    const csiFinal = match[3]
    if (csiFinal === 'm' && csiIntermediate === '' && /^[0-9;:]*$/.test(csiParams)) {
      applySgrSequence(state, csiParams)
    }
    lastIndex = ANSI_TOKEN_PATTERN.lastIndex
    match = ANSI_TOKEN_PATTERN.exec(normalized)
  }

  if (lastIndex < normalized.length) {
    appendText(normalized.slice(lastIndex))
  }

  return {
    plainText: plainChunks.join(''),
    segments,
  }
}
