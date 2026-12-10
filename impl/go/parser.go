package caison

import (
	"fmt"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

// cursor walks the input by byte offset. Position is derived on demand rather
// than tracked, so the cursor stays cheap to rewind.
type cursor struct {
	s string
	i int
	n int
}

func (c *cursor) pos(at int) (line, col int) {
	line = 1 + strings.Count(c.s[:at], "\n")
	nl := strings.LastIndex(c.s[:at], "\n")
	return line, at - nl
}

func (c *cursor) errAt(msg string, at int) *Error {
	line, col := c.pos(at)
	return &Error{Reason: msg, Line: line, Col: col}
}

func (c *cursor) err(msg string) *Error { return c.errAt(msg, c.i) }

func (c *cursor) eof() bool { return c.i >= c.n }

func (c *cursor) peek() byte {
	if c.i < c.n {
		return c.s[c.i]
	}
	return 0
}

func (c *cursor) startsWith(p string) bool { return strings.HasPrefix(c.s[c.i:], p) }

// skipWS skips whitespace and comments. Whitespace is insignificant except
// inside strings; comments run `#` to end of line and may appear anywhere
// whitespace may (SPEC §2.1).
func (c *cursor) skipWS(newlines bool) {
	for c.i < c.n {
		switch ch := c.s[c.i]; {
		case ch == '#':
			if j := strings.IndexByte(c.s[c.i:], '\n'); j < 0 {
				c.i = c.n
			} else {
				c.i += j
			}
		case ch == '\n':
			if !newlines {
				return
			}
			c.i++
		case ch == ' ' || ch == '\t' || ch == '\r':
			c.i++
		default:
			return
		}
	}
}

var escapes = map[byte]string{
	'n': "\n", 't': "\t", 'r': "\r", 'b': "\b", 'f': "\f",
	'"': "\"", '\\': "\\", '/': "/",
}

const allowedEscapes = `\" \\ \/ \b \f \n \r \t \uXXXX`

// hex4At reads the four hex digits of the \u escape whose backslash is at
// `at`, or returns -1.
func (c *cursor) hex4At(at int) int {
	if at+6 > c.n {
		return -1
	}
	v := 0
	for _, h := range []byte(c.s[at+2 : at+6]) {
		switch {
		case h >= '0' && h <= '9':
			v = v*16 + int(h-'0')
		case h >= 'a' && h <= 'f':
			v = v*16 + int(h-'a') + 10
		case h >= 'A' && h <= 'F':
			v = v*16 + int(h-'A') + 10
		default:
			return -1
		}
	}
	return v
}

// parseEscape reads one escape at the backslash under the cursor: exactly
// JSON's set (SPEC §2.3), with UTF-16 surrogate pairs joined. Errors point at
// the backslash.
func (c *cursor) parseEscape(start int) (string, *Error) {
	at := c.i
	if at+1 >= c.n {
		return "", c.errAt("Unclosed string", start)
	}
	if v, ok := escapes[c.s[at+1]]; ok {
		c.i = at + 2
		return v, nil
	}
	if c.s[at+1] != 'u' {
		e, _ := utf8.DecodeRuneInString(c.s[at+1:])
		return "", c.errAt(fmt.Sprintf("Invalid escape '\\%c' in string (allowed: %s)", e, allowedEscapes), at)
	}
	hi := c.hex4At(at)
	if hi < 0 {
		return "", c.errAt(`Invalid \u escape: expected 4 hex digits`, at)
	}
	lone := fmt.Sprintf(`Lone surrogate \u%04x in string`, hi)
	if hi >= 0xDC00 && hi <= 0xDFFF {
		return "", c.errAt(lone, at)
	}
	if hi < 0xD800 || hi > 0xDBFF {
		c.i = at + 6
		return string(rune(hi)), nil
	}
	loAt := at + 6
	lo := -1
	if strings.HasPrefix(c.s[loAt:], `\u`) {
		lo = c.hex4At(loAt)
	}
	if lo >= 0xDC00 && lo <= 0xDFFF {
		c.i = loAt + 6
		return string(rune(0x10000 + (hi-0xD800)<<10 + (lo - 0xDC00))), nil
	}
	return "", c.errAt(lone, at)
}

// isNameChar reports whether r may appear in a SPEC §5 `name`: letters,
// digits, '_', '-', '.'.
func isNameChar(r rune) bool {
	return unicode.IsLetter(r) || unicode.IsNumber(r) || r == '_' || r == '-' || r == '.'
}

func (c *cursor) parseString() (string, *Error) {
	start := c.i
	if c.peek() != '"' {
		return "", c.err("Expected a string")
	}
	c.i++
	var b strings.Builder
	for {
		if c.eof() {
			return "", c.errAt("Unclosed string", start)
		}
		ch := c.s[c.i]
		switch ch {
		case '"':
			c.i++
			return b.String(), nil
		case '\\':
			r, err := c.parseEscape(start)
			if err != nil {
				return "", err
			}
			b.WriteString(r)
		default:
			b.WriteByte(ch)
			c.i++
		}
	}
}

func (c *cursor) parseNumber() (float64, *Error) {
	start := c.i
	if c.peek() == '+' || c.peek() == '-' {
		c.i++
	}
	for c.i < c.n {
		ch := c.s[c.i]
		isNum := (ch >= '0' && ch <= '9') || ch == '.' || ch == 'e' || ch == 'E' || ch == '+' || ch == '-'
		if !isNum {
			break
		}
		// stop at a sign that is not part of an exponent
		if (ch == '+' || ch == '-') && !(c.s[c.i-1] == 'e' || c.s[c.i-1] == 'E') {
			break
		}
		c.i++
	}
	text := c.s[start:c.i]
	// SPEC §2.3: all numbers are IEEE-754 doubles
	v, err := strconv.ParseFloat(text, 64)
	if err != nil {
		return 0, c.errAt("Invalid number "+strconv.Quote(text), start)
	}
	return v, nil
}

func (c *cursor) parseBareProp() string {
	k := c.i
	for c.i < c.n && c.s[c.i] != ',' && c.s[c.i] != '}' && c.s[c.i] != '\n' {
		c.i++
	}
	return strings.TrimSpace(c.s[k:c.i])
}

func (c *cursor) parseAnnotation() (Annotation, *Error) {
	start := c.i
	c.i++ // '@'
	j := c.i
	for c.i < c.n {
		r := rune(c.s[c.i])
		if !unicode.IsLetter(r) && !unicode.IsDigit(r) && r != '_' && r != '-' {
			break
		}
		c.i++
	}
	name := c.s[j:c.i]
	if name == "" {
		return Annotation{}, c.errAt("Annotation needs a name", start)
	}

	var args *string
	save := c.i
	c.skipWS(false)
	if c.peek() == '(' {
		openAt := c.i
		c.i++
		k := strings.IndexByte(c.s[c.i:], ')')
		if k < 0 {
			return Annotation{}, c.errAt("Unclosed annotation arguments", openAt)
		}
		a := strings.Trim(strings.TrimSpace(c.s[c.i:c.i+k]), `"`)
		args = &a
		c.i += k + 1
	} else {
		c.i = save
	}

	props := map[string]string{}
	save = c.i
	c.skipWS(false)
	if c.peek() == '{' {
		openAt := c.i
		c.i++
		for {
			c.skipWS(true)
			if c.eof() {
				return Annotation{}, c.errAt("Unclosed annotation properties", openAt)
			}
			if c.peek() == '}' {
				c.i++
				break
			}
			k := c.i
			for c.i < c.n && c.s[c.i] != ':' && c.s[c.i] != ',' && c.s[c.i] != '}' {
				c.i++
			}
			pname := strings.TrimSpace(c.s[k:c.i])
			if c.peek() != ':' {
				return Annotation{}, c.errAt("Malformed annotation property: expected a colon", k)
			}
			c.i++
			c.skipWS(true)
			if c.peek() == '"' {
				v, err := c.parseString()
				if err != nil {
					return Annotation{}, err
				}
				props[pname] = v
			} else {
				props[pname] = c.parseBareProp()
			}
			c.skipWS(true)
			if c.peek() == ',' {
				c.i++ // trailing comma permitted (§5)
			}
		}
	} else {
		c.i = save
	}
	return Annotation{Name: name, Args: args, Properties: props}, nil
}
