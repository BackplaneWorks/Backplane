// Function body receives rows for the requested kinds. Coordinates are mm.
type Fields = Record<string,string>
type Point = [number,number]
type Row = {id:string} & Record<string,unknown>
type Part = Row & {ref:string,value:string,fields:Fields,at:Point,rot:number}
declare const rows: Partial<{
  symbol: (Part & {lib:string,unit:number,sheet:string})[]
  footprint: (Part & {layer:string,lib?:string})[]
  pad: Row[], via: Row[], arc: Row[], wire: Row[], label: Row[], junction: Row[], no_connect: Row[]
  net: string[]
  track: (Row & {net:string,layer:string,width:number,from:Point,to:Point})[]
  zone: (Row & {name:string,net:string,clearance:number,min_width:number,priority:number})[]
}>
type Edit = {id:string} & (
  {value?:string,fields?:Fields} // symbol, custom fields only
  | {value?:string,at?:Point,rot?:number} // footprint
  | {width:number} // track
  | {name?:string,priority?:number,clearance?:number,min_width?:number} // zone
)
type Result = {value?:unknown, edits?:Edit[]}
