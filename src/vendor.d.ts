declare module "topojson-client" {
  export function feature(topology: unknown, object: unknown): GeoJSON.FeatureCollection;
}
declare module "world-atlas/*" {
  const topo: { objects: Record<string, unknown> } & Record<string, unknown>;
  export default topo;
}
