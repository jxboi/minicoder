// Card geometry, shared by the node component and code that places nodes
// before React Flow has measured them.
export const NODE_WIDTH = 220;
export const GRID = 20;
export const HEADER_H = 40;
export const BODY_PAD = 6;
export const ROW_H = 24;

/** Y of the center of port row `row`, from the card's top edge. */
export const portCenterY = (row: number) => HEADER_H + BODY_PAD + row * ROW_H + ROW_H / 2;

export const nodeHeight = (rows: number) => HEADER_H + (rows > 0 ? BODY_PAD * 2 + rows * ROW_H : 0);
