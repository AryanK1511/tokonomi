declare module "core-js-pure/es/json" {
  const json: {
    parse(
      text: string,
      reviver: (key: string, value: unknown, context: { source?: string }) => unknown,
    ): unknown;
    rawJSON(source: string): object;
    stringify(
      value: unknown,
      replacer: (key: string, value: unknown) => unknown,
      space: number,
    ): string;
  };
  export default json;
}
