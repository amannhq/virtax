import type { Certificate } from "@/api/types/certificates";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { called, counted } from "../words";

export function certificateActions(certificate: Certificate, describe: () => void): (Action | "line")[] {
  const name = called(certificate, certificate.id);
  return [
    {
      label: "Renew now",
      does: () => api.certificate.renew({ certificate: certificate.id }),
      done: `Asked ${certificate.source.kind === "issuer" ? certificate.source.issuer : "its issuer"} for ${name} anew`,
      off: certificate.source.kind === "secrets" ? "A certificate made elsewhere is renewed by setting its two secrets anew" : undefined,
    },
    { label: "Edit name, labels and tags", does: async () => describe() },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.certificate.remove({ certificate: certificate.id }),
      asks: {
        title: `Remove ${name}?`,
        says:
          certificate.source.kind === "issuer"
            ? "The certificate and its key are gone for good; a new one can be got from the issuer. A certificate that hosts still show cannot be removed."
            : "The cluster forgets the certificate; the two secrets it was made from stay in their store. A certificate that hosts still show cannot be removed.",
        confirm: "Remove certificate",
        typed: name,
      },
      done: `Removed ${name}`,
    },
  ];
}

export const forEachCertificate: ForEach<Certificate>[] = [
  {
    label: "Renew now",
    each: (certificate) => api.certificate.renew({ certificate: certificate.id }),
    takes: (certificate) => certificate.source.kind === "issuer",
    done: (count) => `Asked for ${counted(count, "certificate", "certificates")} anew`,
  },
  {
    label: "Remove",
    emphasis: "danger",
    each: (certificate) => api.certificate.remove({ certificate: certificate.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "certificate", "certificates")}?`,
      says: "They are gone for good. Those that hosts still show are not removed.",
      confirm: `Remove ${counted(count, "certificate", "certificates")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "certificate", "certificates")}`,
  },
];
