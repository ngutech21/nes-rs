; Deterministic NROM scene for PPU rendering integration tests.
; ca65 -o rendering.o rendering.s
; ld65 -C rendering.cfg -o rendering.nes rendering.o

.macro VRAM addr, value
    lda $2002
    lda #>(addr)
    sta $2006
    lda #<(addr)
    sta $2006
    lda #(value)
    sta $2007
.endmacro

.macro OAM index, sprite_y, tile, attr, sprite_x
    lda #(index)
    sta $2003
    lda #(sprite_y)
    sta $2004
    lda #(tile)
    sta $2004
    lda #(attr)
    sta $2004
    lda #(sprite_x)
    sta $2004
.endmacro

.segment "HEADER"
    .byte "NES", $1A
    .byte 2, 1       ; 32K PRG, 8K CHR
    .byte 1          ; vertical nametable mirroring
    .byte 0, 0, 0, 0, 0, 0, 0, 0, 0

.segment "CODE"
reset:
    sei
    cld
    ldx #$FF
    txs

    lda #0
    sta $2000        ; NMI off, 8x8 sprites, pattern table 0, nametable 0
    sta $2001        ; rendering off while initializing
    sta $4015

    VRAM $3F00, $0F  ; universal background
    VRAM $3F01, $21  ; background palette 0, color 1
    VRAM $3F02, $22  ; background palette 0, color 2
    VRAM $3F03, $23  ; background palette 0, color 3
    VRAM $3F11, $31  ; sprite palette 0, color 1

    ; With coarse X=30 and fine X=4, these tiles form a known boundary.
    VRAM $201E, 1    ; color 2
    VRAM $201F, 2    ; color 3
    VRAM $2401, 1    ; color 2 in the horizontally adjacent nametable

    ; Park every sprite off screen before placing the three test sprites.
    lda #0
    sta $2003
    ldx #0
park_sprites:
    lda #$FF
    sta $2004
    inx
    bne park_sprites

    OAM 4, 31, 3, $00, 32   ; sprite 1: foreground
    OAM 8, 31, 3, $20, 48   ; sprite 2: behind opaque background
    OAM 12, 31, 3, $00, 64  ; sprite 3: foreground

    ; PPUADDR writes leave nametable-select bits in t; clear them explicitly.
    lda #0
    sta $2000

    ; coarse X=30, fine X=4; coarse Y=0, fine Y=0.
    lda $2002
    lda #$F4
    sta $2005
    lda #$00
    sta $2005

    lda #$1E         ; show background and sprites, including left edge
    sta $2001
forever:
    jmp forever

.segment "CHARS"
; Tile 0: solid color 1.
.repeat 8
    .byte $FF
.endrepeat
.repeat 8
    .byte $00
.endrepeat
; Tile 1: solid color 2.
.repeat 8
    .byte $00
.endrepeat
.repeat 8
    .byte $FF
.endrepeat
; Tile 2: solid color 3.
.repeat 8
    .byte $FF
.endrepeat
.repeat 8
    .byte $FF
.endrepeat
; Tile 3: solid color 1, used by sprites.
.repeat 8
    .byte $FF
.endrepeat
.repeat 8
    .byte $00
.endrepeat
.res $2000 - 64, 0

.segment "VECTORS"
    .word reset, reset, reset
