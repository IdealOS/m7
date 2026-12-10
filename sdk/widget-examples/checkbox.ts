// checkbox: A box that's ticked or not, with a label.
import { checkbox, signal, vstack } from "@idealos/sdk";

export default () => {
  const [read, setRead] = signal(true);
  return vstack({ padding: 16, gap: 10 },
    checkbox({ label: "Middlemarch", checked: read, onChange: setRead }),
    checkbox({ label: "Dune", checked: false }));
};
