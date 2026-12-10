import { text } from "@circular/core";

export const guide = text({ text: $NOTE })
  .view("markdown").label("Getting started").at(0, 0).size(480, 600);
